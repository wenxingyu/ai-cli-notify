mod network;
mod platform;

use notify_config::{Environment, Settings, CHANNELS};
use notify_core::{format_duration, Policy};
use notify_state::{ClaimResult, Fingerprint, Store};
use notify_types::{now_ms, Notification, NotificationKind};
use serde::Serialize;
use serde_json::Value;
use std::{io, path::Path};

pub use network::{summary, telegram_check};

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
}
impl Outcome {
    fn from(channel: &'static str, result: Result<(), String>) -> Self {
        Self {
            channel,
            ok: result.is_ok(),
            error: result.err(),
        }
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

pub fn deliver(
    settings: &Settings,
    env: &Environment,
    state: &Store,
    note: &Notification,
    force: bool,
    skip_dedupe: bool,
    native_bridge: bool,
) -> io::Result<Delivery> {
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
        .partition(|name| !matches!(*name, "desktop" | "sound") || platform::available(env));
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
        let mut started = Vec::new();
        for channel in enabled
            .iter()
            .copied()
            .filter(|name| matches!(*name, "desktop" | "sound"))
        {
            started.push((
                channel,
                workers.spawn(move || platform::send(channel, settings, env, note, native_bridge)),
            ));
        }
        let enrichment = if note.task.skip_summary {
            None
        } else {
            Some(summary(
                settings,
                env,
                &note.task.title,
                &note.task.user_text,
                &note.task.output,
            ))
        };
        let summary_text = enrichment.as_ref().and_then(|v| v["summary"].as_str());
        let rendered = Rendered::new(note, summary_text);
        let mut remote = Vec::new();
        for channel in enabled
            .iter()
            .copied()
            .filter(|name| !matches!(*name, "desktop" | "sound"))
        {
            let rendered = rendered.clone();
            remote.push((
                channel,
                std::thread::Builder::new().spawn_scoped(workers, move || {
                    network::send(channel, settings, env, note, &rendered)
                }),
            ));
        }
        let mut results: Vec<_> = started
            .into_iter()
            .map(|(channel, join)| {
                Outcome::from(
                    channel,
                    join.join()
                        .unwrap_or_else(|_| Err("notification worker failed".into())),
                )
            })
            .collect();
        for (channel, worker) in remote {
            let outcome = worker.map_err(|e| e.to_string()).and_then(|join| {
                join.join()
                    .unwrap_or_else(|_| Err("notification worker failed".into()))
            });
            results.push(Outcome::from(channel, outcome));
        }
        let diagnostics = if let Some(enrichment) = enrichment {
            let used = enrichment["ok"] == true;
            let mut details = serde_json::json!({"attempted":true,"used":used});
            for key in ["error", "status"] {
                if let Some(value) = enrichment.get(key) {
                    details[key] = value.clone();
                }
            }
            details
        } else {
            serde_json::json!({"attempted":false,"used":false,"skipped":true,"reason":"skipSummary"})
        };
        (results, diagnostics)
    });
    results.sort_by_key(|outcome| CHANNELS.iter().position(|name| *name == outcome.channel));
    if let Some(claim) = claim {
        if results.iter().any(|item| item.ok) {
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
pub(super) struct Rendered {
    pub title: String,
    pub task: String,
    pub source: String,
    pub project: String,
    pub meta: String,
    pub has_summary: bool,
}
impl Rendered {
    fn new(note: &Notification, summary: Option<&str>) -> Self {
        let source = match note.source.as_str() {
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
        .to_owned();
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
        let duration = note
            .task
            .duration_ms
            .map(|ms| format!("\nDuration: {}", format_duration(ms)))
            .unwrap_or_default();
        let meta = format!("{label} at: {timestamp}{duration}\nSource: {source}");
        Self {
            title,
            task,
            source,
            project,
            meta,
            has_summary: summary.is_some(),
        }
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
