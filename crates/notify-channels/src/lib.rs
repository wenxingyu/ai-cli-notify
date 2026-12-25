mod network;
mod platform;
mod webhook;

use notify_config::{Environment, Settings, CHANNELS};
use notify_core::{format_duration, Policy};
use notify_state::{ClaimResult, Fingerprint, Store};
use notify_types::{now_ms, Notification, NotificationKind};
use serde::Serialize;
use serde_json::Value;
use std::{
    io,
    path::Path,
    sync::{mpsc, Arc, Mutex, OnceLock},
    time::Duration,
};

pub use network::telegram_check;
pub use notify_summary::summary;
#[cfg(windows)]
pub use platform::run_windows_popup;

#[derive(Debug, Serialize)]
pub struct Delivery {
    pub skipped: bool,
    pub reason: Option<String>,
    pub results: Vec<Outcome>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<Value>,
}
#[derive(Debug, Serialize)]
pub struct Outcome {
    pub channel: &'static str,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub stage: Stage,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub destinations: Vec<Destination>,
}

/// Whether the transport or receiving service acknowledged a delivery.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    NotSent,
    Sent,
    Confirmed,
    Rejected,
    Unknown,
}

#[derive(Debug, Serialize)]
pub struct Destination {
    pub index: usize,
    pub provider: &'static str,
    pub format: &'static str,
    pub ok: bool,
    pub stage: Stage,
    pub attempts: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Outcome {
    fn from(channel: &'static str, stage: Stage, result: Result<(), String>) -> Self {
        Self {
            channel,
            ok: result.is_ok(),
            error: result.err(),
            stage,
            message_id: None,
            destinations: Vec::new(),
        }
    }

    fn failed(channel: &'static str, stage: Stage, error: impl Into<String>) -> Self {
        Self::from(channel, stage, Err(error.into()))
    }

    fn should_claim(&self) -> bool {
        self.ok
            || self.stage == Stage::Unknown
            || self
                .destinations
                .iter()
                .any(|destination| destination.ok || destination.stage == Stage::Unknown)
    }
}

impl Delivery {
    pub fn skip(reason: impl Into<String>) -> Self {
        Self {
            skipped: true,
            reason: Some(reason.into()),
            results: Vec::new(),
            summary: None,
        }
    }
    pub fn lines(&self) -> Vec<String> {
        if let Some(reason) = &self.reason {
            return vec![format!("已跳过提醒: {reason}")];
        }
        self.results
            .iter()
            .map(|item| {
                let status = if item.ok { "OK" } else { "FAIL" };
                match &item.error {
                    Some(error) => format!("{status} {}: {error}", item.channel),
                    None => format!("{status} {}", item.channel),
                }
            })
            .collect()
    }
}

#[derive(Clone)]
pub struct DeliveryRequest {
    pub settings: Settings,
    pub environment: Environment,
    pub state: Store,
    pub notification: Notification,
    pub force: bool,
    pub skip_dedupe: bool,
    pub native_bridge: bool,
    pub desktop_sink: Option<DesktopSink>,
}

#[derive(Clone, Debug, serde::Deserialize, Serialize)]
pub struct DesktopNotice {
    pub title: String,
    pub body: String,
}

pub type DesktopSink = Arc<dyn Fn(DesktopNotice) -> bool + Send + Sync>;

struct Job(DeliveryRequest, mpsc::SyncSender<io::Result<Delivery>>);
static DISPATCHER: OnceLock<Option<mpsc::SyncSender<Job>>> = OnceLock::new();

/// This handle acknowledges admission to the local queue. The result reports delivery separately.
pub struct DeliveryTicket(mpsc::Receiver<io::Result<Delivery>>);

impl DeliveryTicket {
    pub fn wait(self) -> io::Result<Delivery> {
        self.0
            .recv()
            .map_err(|_| io::Error::other("notification worker stopped"))?
    }
}

pub fn submit(request: DeliveryRequest) -> io::Result<DeliveryTicket> {
    let queue = DISPATCHER
        .get_or_init(dispatcher)
        .as_ref()
        .ok_or_else(|| io::Error::other("notification workers unavailable"))?;
    let (send, recv) = mpsc::sync_channel(1);
    queue
        .try_send(Job(request, send))
        .map_err(|error| match error {
            mpsc::TrySendError::Full(_) => {
                io::Error::new(io::ErrorKind::WouldBlock, "notification queue is full")
            }
            mpsc::TrySendError::Disconnected(_) => {
                io::Error::other("notification workers unavailable")
            }
        })?;
    Ok(DeliveryTicket(recv))
}

fn dispatcher() -> Option<mpsc::SyncSender<Job>> {
    let (send, recv) = mpsc::sync_channel::<Job>(32);
    let recv = Arc::new(Mutex::new(recv));
    let mut started = 0;
    for _ in 0..4 {
        let recv = recv.clone();
        if std::thread::Builder::new()
            .name("notify-delivery".into())
            .spawn(move || loop {
                let job = recv.lock().expect("delivery receiver").recv();
                let Ok(Job(request, reply)) = job else { break };
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    deliver_now(&request)
                }))
                .unwrap_or_else(|_| Err(io::Error::other("notification delivery failed")));
                let _ = reply.send(outcome);
            })
            .is_ok()
        {
            started += 1;
        }
    }
    (started > 0).then_some(send)
}

pub fn deliver(
    settings: &Settings,
    env: &Environment,
    state: &Store,
    note: &Notification,
    force: bool,
    skip_dedupe: bool,
    native_bridge: bool,
) -> io::Result<Delivery> {
    submit(DeliveryRequest {
        settings: settings.clone(),
        environment: env.clone(),
        state: state.clone(),
        notification: note.clone(),
        force,
        skip_dedupe,
        native_bridge,
        desktop_sink: None,
    })?
    .wait()
}

pub trait ChannelAdapter {
    fn send(&self, request: &ChannelRequest<'_>) -> Outcome;
}

#[derive(Clone, Copy)]
pub struct ChannelRequest<'a> {
    pub settings: &'a Settings,
    pub environment: &'a Environment,
    pub notification: &'a Notification,
    pub native_bridge: bool,
    pub enrichment: Option<&'a notify_summary::SummaryResult>,
    pub desktop_sink: Option<&'a DesktopSink>,
}

struct Builtin(&'static str, bool);
impl ChannelAdapter for Builtin {
    fn send(&self, request: &ChannelRequest<'_>) -> Outcome {
        let ChannelRequest {
            settings,
            environment,
            notification,
            native_bridge,
            enrichment,
            desktop_sink,
        } = *request;
        if self.1 {
            if self.0 == "desktop" {
                if let Some(sink) = desktop_sink {
                    let (title, body) = platform::desktop_titles(settings, notification);
                    if sink(DesktopNotice { title, body }) {
                        return Outcome::from("desktop", Stage::Sent, Ok(()));
                    }
                }
            }
            return platform::send(self.0, settings, environment, notification, native_bridge);
        }
        let rendered = Rendered::new(notification, enrichment);
        match self.0 {
            "webhook" => webhook::send(settings, environment, notification, &rendered),
            name => network::send(name, settings, environment, notification, &rendered),
        }
    }
}

fn deliver_now(request: &DeliveryRequest) -> io::Result<Delivery> {
    let DeliveryRequest {
        settings,
        environment: env,
        state,
        notification: note,
        force,
        skip_dedupe,
        native_bridge,
        desktop_sink,
    } = request;
    let (force, skip_dedupe, native_bridge) = (*force, *skip_dedupe, *native_bridge);
    let desktop_sink = desktop_sink.as_ref();
    let policy = Policy {
        enabled: settings.source_enabled(&note.source),
        watch_only: settings.watch_only(),
        min_duration_ms: settings.threshold_ms(&note.source),
        force,
    };
    if let Some(reason) = policy.skip_reason(note) {
        return Ok(Delivery::skip(reason));
    }
    let configured: Vec<_> = CHANNELS
        .into_iter()
        .filter(|channel| settings.channel_enabled(&note.source, channel))
        .collect();
    let (enabled, unsupported): (Vec<_>, Vec<_>) = configured
        .into_iter()
        .partition(|name| !matches!(*name, "desktop" | "sound") || platform::available(name, env));
    if enabled.is_empty() {
        return Ok(Delivery::skip(if unsupported.is_empty() {
            "No notification channels enabled".into()
        } else {
            format!("Unsupported on this platform: {}", unsupported.join("/"))
        }));
    }
    let claim = if skip_dedupe {
        None
    } else if let Some(fingerprint) = Fingerprint::for_notification(note) {
        match state.claim(fingerprint, settings.dedupe_ms(env))? {
            ClaimResult::Duplicate => {
                return Ok(Delivery::skip(format!(
                    "duplicate notification suppressed for {}",
                    note.source
                )))
            }
            ClaimResult::Held(lock) => Some(lock),
        }
    } else {
        None
    };
    let (mut results, diagnostics) = std::thread::scope(|workers| {
        let request = ChannelRequest {
            settings,
            environment: env,
            notification: note,
            native_bridge,
            enrichment: None,
            desktop_sink,
        };
        let mut started = Vec::new();
        for channel in enabled
            .iter()
            .copied()
            .filter(|name| matches!(*name, "desktop" | "sound"))
        {
            started.push((
                channel,
                std::thread::Builder::new()
                    .spawn_scoped(workers, move || Builtin(channel, true).send(&request)),
            ));
        }
        let mut remote = Vec::new();
        let network_names: Vec<_> = enabled
            .iter()
            .copied()
            .filter(|name| !matches!(*name, "desktop" | "sound"))
            .collect();
        let (enrichment, diagnostics) = if note.task.skip_summary || network_names.is_empty() {
            let reason = if note.task.skip_summary {
                "skipSummary"
            } else {
                "localOnly"
            };
            (
                None,
                serde_json::json!({"attempted":false,"used":false,"skipped":true,"reason":reason}),
            )
        } else {
            let rendered = Rendered::new(note, None);
            let budget = notify_config::number(&settings.value()["summary"]["deliveryBudgetMs"])
                .unwrap_or(0.0)
                .clamp(0.0, 30_000.0) as u64;
            let prepared = notify_summary::enqueue(
                settings,
                env,
                &note.task.title,
                &note.task.user_text,
                &note.task.output,
                &rendered.meta,
            );
            let (enrichment, attempted) = match prepared {
                Ok(ticket) => (ticket.result(Duration::from_millis(budget)), true),
                Err(error) => (Some(error), false),
            };
            let mut diagnostic = serde_json::json!({"attempted":attempted,"used":false});
            if let Some(summary) = &enrichment {
                diagnostic["used"] = serde_json::json!(summary.text.is_some());
                if let Some(error) = summary.error {
                    diagnostic["error"] = serde_json::json!(error);
                }
                if let Some(status) = summary.status {
                    diagnostic["status"] = serde_json::json!(status);
                }
                if summary.error == Some("disabled") {
                    diagnostic["skipped"] = serde_json::json!(true);
                }
            } else {
                diagnostic["skipped"] = serde_json::json!(true);
                diagnostic["reason"] = serde_json::json!("deliveryBudget");
            }
            (enrichment, diagnostic)
        };
        for channel in network_names {
            let enrichment = enrichment.clone();
            remote.push((
                channel,
                std::thread::Builder::new().spawn_scoped(workers, move || {
                    Builtin(channel, false).send(&ChannelRequest {
                        enrichment: enrichment.as_ref(),
                        ..request
                    })
                }),
            ));
        }
        let results: Vec<_> = started
            .into_iter()
            .chain(remote)
            .map(|(name, worker)| match worker {
                Ok(join) => join.join().unwrap_or_else(|_| {
                    Outcome::failed(name, Stage::Unknown, "notification worker failed")
                }),
                Err(_) => {
                    Outcome::failed(name, Stage::NotSent, "unable to start notification worker")
                }
            })
            .collect();
        (results, diagnostics)
    });
    results.sort_by_key(|outcome| CHANNELS.iter().position(|name| *name == outcome.channel));
    if let Some(claim) = claim {
        if results.iter().any(Outcome::should_claim) {
            claim.commit(now_ms())?;
        } else {
            claim.release();
        }
    }
    Ok(Delivery {
        skipped: false,
        reason: None,
        results,
        summary: Some(diagnostics),
    })
}

#[derive(Clone)]
struct Rendered {
    pub title: String,
    pub task: String,
    pub source: String,
    pub project: String,
    pub meta: String,
    pub has_summary: bool,
    pub timestamp: String,
    pub duration: Option<String>,
    pub summary_failure: Option<String>,
}
impl Rendered {
    fn new(note: &Notification, enrichment: Option<&notify_summary::SummaryResult>) -> Self {
        let summary = enrichment.and_then(|result| result.text.as_deref());
        let source = source_name(&note.source).to_owned();
        let project = note
            .cwd
            .as_deref()
            .and_then(project_name)
            .unwrap_or_default();
        let task = summary.unwrap_or(&note.task.title).to_owned();
        let title = if project.is_empty() {
            format!("[{source}] {task}")
        } else {
            format!("[{source}] {project}: {task}")
        };
        let label = match note.kind {
            NotificationKind::Complete => "Completed",
            NotificationKind::Error => "Failed",
            NotificationKind::Confirm => "Alert",
        };
        let timestamp = i64::try_from(note.timestamp)
            .ok()
            .and_then(chrono::DateTime::from_timestamp_millis)
            .map(|dt| {
                dt.with_timezone(&chrono::FixedOffset::east_opt(8 * 3600).unwrap())
                    .format("%Y/%-m/%-d %H:%M:%S")
                    .to_string()
            })
            .unwrap_or_default();
        let duration = note.task.duration_ms.map(format_duration);
        let duration_line = duration
            .as_ref()
            .map(|value| format!("\nDuration: {value}"))
            .unwrap_or_default();
        let meta = format!("{label} at: {timestamp}{duration_line}\nSource: {source}");
        let summary_failure = enrichment.and_then(|result| {
            let label = match result.error? {
                "timeout" => "请求超时",
                "http_error" => "HTTP 请求失败",
                "network_error" => "网络错误",
                "invalid_json" => "响应不是合法 JSON",
                "empty_summary" => "未返回摘要",
                "missing_api_key" => "缺少 API Key",
                "invalid_request" => "请求参数无效",
                "disabled" | "queue_full" | "worker_unavailable" => return None,
                _ => "摘要生成失败",
            };
            let status = result
                .status
                .map(|value| format!(" HTTP {value}"))
                .unwrap_or_default();
            Some(format!("{label}{status}，已显示原文"))
        });
        Self {
            title,
            task,
            source,
            project,
            meta,
            has_summary: summary.is_some(),
            timestamp,
            duration,
            summary_failure,
        }
    }
}

fn source_name(source: &str) -> &str {
    match source {
        "claude" => "Claude",
        "codex" => "Codex",
        "gemini" => "Gemini",
        "opencode" => "OpenCode",
        "herdr" => "Herdr",
        "zcode" => "ZCode",
        "deepseek" => "DeepSeek Harness",
        "grok" => "Grok CLI",
        "antigravity" => "Antigravity",
        other => other,
    }
}

fn project_name(path: &Path) -> Option<String> {
    let package = path.join("package.json");
    std::fs::read(package)
        .ok()
        .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
        .and_then(|v| v["name"].as_str().map(str::to_owned))
        .or_else(|| {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
}

fn truncate(text: &str, limit: usize, suffix: &str) -> String {
    if text.encode_utf16().count() <= limit {
        return text.to_owned();
    }
    let keep = limit.saturating_sub(suffix.encode_utf16().count());
    let mut size = 0;
    let kept: String = text
        .chars()
        .take_while(|ch| {
            size += ch.len_utf16();
            size <= keep
        })
        .collect();
    format!("{kept}{suffix}")
}
