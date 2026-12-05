use notify_channels::{DeliveryRequest, DesktopNotice, DesktopSink};
use notify_config::{Edit, Environment, Paths, Settings, Snapshot};
use notify_core::Session;
use notify_daemon::{successful, unavailable, Profile};
use notify_sources::{
    adapter, adapters, mount_deepseek_desktop, HookStatus, InstallContext, Platform, SourceId,
    Transport,
};
use notify_state::Store;
use notify_types::{now_ms, Event, EventKind, Origin, Task};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::{
    fs,
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

pub type Result<T> = std::result::Result<T, DesktopError>;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopError {
    pub code: &'static str,
    pub message: String,
    pub retryable: bool,
}

impl DesktopError {
    pub fn new(code: &'static str, message: impl Into<String>, retryable: bool) -> Self {
        Self {
            code,
            message: message.into(),
            retryable,
        }
    }
    fn io(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::InvalidData => Self::new(
                "INVALID_DATA",
                "Configuration or runtime data is invalid",
                false,
            ),
            io::ErrorKind::PermissionDenied => {
                Self::new("PERMISSION_DENIED", "Access denied", false)
            }
            io::ErrorKind::InvalidInput => {
                Self::new("INVALID_REQUEST", "Invalid desktop request", false)
            }
            _ if unavailable(&error) => Self::new(
                "UNAVAILABLE",
                "The requested file or runtime service is unavailable",
                true,
            ),
            _ => Self::new("RUNTIME_ERROR", "The runtime operation failed", true),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConfigPatch {
    pub revision: String,
    pub patch: Value,
}

#[derive(Serialize)]
pub struct ConfigWrite {
    pub status: &'static str,
    #[serde(flatten)]
    pub snapshot: Snapshot,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookAction {
    Install,
    Uninstall,
    Mount,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HookResult {
    pub ok: bool,
    pub output: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<&'static str>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WatchOptions {
    pub sources: String,
    pub interval_ms: u64,
    pub gemini_quiet_ms: u64,
    pub claude_quiet_ms: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchUpdate {
    pub running: bool,
    pub daemon_reachable: bool,
    pub lines: Vec<String>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum OpenTarget {
    DataDir,
    WatchLog,
    HookSettings { source: SourceId },
    ProjectLink { url: String },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenResult {
    pub log_ready: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NotifyTest {
    pub source: SourceId,
    pub title: String,
    pub duration_minutes: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TestResult {
    pub output: String,
    pub native_desktop: Option<DesktopNotice>,
    pub report: notify_channels::Delivery,
}

#[derive(Clone)]
pub struct DesktopService(Arc<DesktopState>);

struct DesktopState {
    paths: Paths,
    base_env: Environment,
    session: String,
    watch: Mutex<WatchSession>,
    config_revision: Mutex<Option<String>>,
    notifications_ready: AtomicBool,
}

#[derive(Default)]
struct WatchSession {
    desired: Option<WatchOptions>,
    running: bool,
    next_attempt: Option<Instant>,
    cursor: LogCursor,
    last_error: Option<&'static str>,
}

#[derive(Default)]
struct LogCursor {
    path: Option<PathBuf>,
    offset: u64,
}

impl DesktopService {
    pub fn new(paths: Paths, base_env: Environment) -> Self {
        Self(Arc::new(DesktopState {
            paths,
            base_env,
            session: format!("desktop-{}-{}", std::process::id(), now_ms()),
            watch: Mutex::new(WatchSession::default()),
            config_revision: Mutex::new(None),
            notifications_ready: AtomicBool::new(false),
        }))
    }

    pub fn system() -> io::Result<Self> {
        let (mut paths, _) = Paths::bootstrap()?;
        let filename = if cfg!(windows) {
            "ai-reminder.exe"
        } else {
            "ai-reminder"
        };
        paths.exe = paths.exe.with_file_name(filename);
        if paths.explicit_env.is_none() {
            paths.recommended_env = paths.data_dir.join(".env");
        }
        Ok(Self::new(paths, Environment::from_process()))
    }

    fn profile(&self) -> Profile {
        let paths = self.0.paths.clone();
        let env = self
            .0
            .base_env
            .clone()
            .load(&paths.candidates, paths.explicit_env.as_deref());
        Profile::new(paths, env)
    }

    pub fn config(&self) -> Result<Snapshot> {
        let profile = self.profile();
        Settings::snapshot(&profile.paths, &profile.env).map_err(DesktopError::io)
    }

    pub fn config_patch(&self, request: ConfigPatch) -> Result<ConfigWrite> {
        let profile = self.profile();
        if request.patch.as_object().is_none_or(|patch| {
            patch.iter().any(|(key, value)| {
                !matches!(key.as_str(), "ui" | "channels" | "sources" | "summary")
                    || !value.is_object()
            })
        }) {
            return Err(DesktopError::new(
                "INVALID_REQUEST",
                "Unsupported desktop settings fields",
                false,
            ));
        }
        let edit = Settings::edit(
            &profile.paths,
            &profile.env,
            &request.revision,
            request.patch,
        )
        .map_err(DesktopError::io)?;
        Ok(match edit {
            Edit::Saved(snapshot) => {
                let _ = profile.request("ReloadConfig", Value::Null);
                ConfigWrite {
                    status: "saved",
                    snapshot,
                }
            }
            Edit::Conflict(snapshot) => ConfigWrite {
                status: "conflict",
                snapshot,
            },
        })
    }

    pub fn config_change(&self) -> Option<String> {
        let snapshot = self.config().ok()?;
        let mut last = self
            .0
            .config_revision
            .lock()
            .expect("desktop config revision");
        if last.as_ref() == Some(&snapshot.revision) {
            return None;
        }
        let replaced = last.replace(snapshot.revision.clone()).is_some();
        if replaced {
            let _ = self.profile().request("ReloadConfig", Value::Null);
        }
        Some(snapshot.revision)
    }

    pub fn ui_setting(&self, key: &str) -> Value {
        self.profile().settings.value()["ui"][key].clone()
    }

    pub fn paths(&self) -> Value {
        self.0.paths.describe()
    }
    pub fn env_status(&self, create_example: bool) -> notify_config::EnvStatus {
        self.0.paths.env_status(create_example)
    }

    fn source_context(&self) -> InstallContext {
        let profile = self.profile();
        let overrides = [
            "CODEX_HOME",
            "OPENCODE_CONFIG_DIR",
            "ZCODE_CONFIG_DIR",
            "GROK_HOME",
            "HERDR_CONFIG_DIR",
            "HERDR_BIN_PATH",
            "DSH_HOME",
        ]
        .into_iter()
        .filter_map(|key| {
            profile.env.nonempty(key).map(|value| {
                let path = if key == "DSH_HOME" && value.starts_with('~') {
                    PathBuf::from(value)
                } else {
                    profile.paths.cwd.join(value)
                };
                (key.to_owned(), path)
            })
        })
        .collect();
        InstallContext {
            home: profile.paths.home,
            data_dir: profile.paths.data_dir,
            executable: profile.paths.exe,
            platform: Platform::current(),
            transport: Transport::Standalone,
            overrides,
        }
    }

    pub fn hooks_status(&self, source: Option<SourceId>) -> Value {
        let ctx = self.source_context();
        Value::Object(adapters().filter(|adapter| source.is_none_or(|id| id == adapter.source_id())).map(|adapter| {
            let id = adapter.source_id();
            let value = if id == SourceId::Herdr && source.is_none() { json!({"supported":true}) }
            else { adapter.hook_status(&ctx).map(hook_value).unwrap_or_else(|_| json!({"installed":false,"settingsPath":adapter.settings_path(&ctx),"error":"Could not read Hook status"})) };
            (id.to_string(),value)
        }).collect())
    }

    pub fn hook_preview(&self, source: SourceId) -> Result<String> {
        adapter(source)
            .preview_hooks(&self.source_context())
            .map_err(|_| {
                DesktopError::new(
                    "HOOK_PREVIEW_FAILED",
                    "Hook preview could not be generated",
                    true,
                )
            })
    }

    pub fn hook_action(&self, action: HookAction, source: SourceId) -> HookResult {
        let ctx = self.source_context();
        let handler = adapter(source);
        let result = match action {
            HookAction::Install => handler.install_hooks(&ctx),
            HookAction::Uninstall => handler.uninstall_hooks(&ctx),
            HookAction::Mount if source == SourceId::Deepseek => mount_deepseek_desktop(&ctx),
            HookAction::Mount => {
                return HookResult {
                    ok: false,
                    output: "DeepSeek is the only source with a desktop mount".into(),
                    error_code: Some("INVALID_TARGET"),
                }
            }
        };
        match result {
            Ok(status) => {
                let mut output = match action {
                    HookAction::Install => {
                        format!("已安装 {source} 集成 -> {}", status.settings_path.display())
                    }
                    HookAction::Uninstall => format!("已卸载 {source} 集成"),
                    HookAction::Mount => {
                        serde_json::to_string(&hook_value(status)).unwrap_or_default()
                    }
                };
                if matches!(action, HookAction::Install) {
                    match source {
                        SourceId::Codex => output.push_str("\n请在 Codex 的 /hooks 中审核并信任新增 hooks。"),
                        SourceId::Grok => output.push_str("\n请在 Grok 的 /hooks 中按 r 重载。对于你信任的项目，使用 /hooks-trust 授权。"),
                        SourceId::Deepseek => if let Ok(preview) = handler.preview_hooks(&ctx) { output.push('\n'); output.push_str(&preview); },
                        _ => (),
                    }
                }
                HookResult {
                    ok: true,
                    output,
                    error_code: None,
                }
            }
            Err(error) => {
                let message = error.to_string();
                let code = match (source, action, message.as_str()) {
                    (
                        SourceId::Deepseek,
                        HookAction::Mount,
                        "DeepSeek Desktop mount is available on macOS",
                    ) => "unsupported_platform",
                    (SourceId::Deepseek, HookAction::Mount, "desktop_not_found") => {
                        "desktop_not_found"
                    }
                    (SourceId::Deepseek, HookAction::Mount, "desktop_profile_uninitialized") => {
                        "desktop_profile_uninitialized"
                    }
                    (SourceId::Deepseek, HookAction::Mount, "desktop_profile_invalid") => {
                        "desktop_profile_invalid"
                    }
                    (SourceId::Deepseek, HookAction::Mount, "desktop_process_check_failed") => {
                        "desktop_process_check_failed"
                    }
                    (SourceId::Deepseek, HookAction::Mount, "desktop_running") => "desktop_running",
                    (SourceId::Deepseek, HookAction::Mount, "desktop_install_failed") => {
                        "desktop_install_failed"
                    }
                    (SourceId::Deepseek, HookAction::Mount, "desktop_registration_mismatch") => {
                        "desktop_registration_mismatch"
                    }
                    (SourceId::Deepseek, HookAction::Mount, _) if matches!(&error, notify_sources::Error::Io(error) if error.kind() == io::ErrorKind::TimedOut) => {
                        "desktop_install_timeout"
                    }
                    (SourceId::Deepseek, HookAction::Install, _) => "local_bundle_failed",
                    (SourceId::Deepseek, HookAction::Uninstall, _)
                        if message.contains("registration is active or unverified") =>
                    {
                        "deepseek_registration_unknown"
                    }
                    (SourceId::Herdr, _, _) if matches!(&error, notify_sources::Error::Io(error) if error.kind() == io::ErrorKind::NotFound) => {
                        "not_found"
                    }
                    (SourceId::Herdr, _, _) if matches!(&error, notify_sources::Error::Io(error) if error.kind() == io::ErrorKind::TimedOut) => {
                        "timeout"
                    }
                    (_, HookAction::Mount, _) => "MOUNT_FAILED",
                    _ => "HOOK_ACTION_FAILED",
                };
                HookResult {
                    ok: false,
                    output: message,
                    error_code: Some(code),
                }
            }
        }
    }

    pub fn watch_start(&self, options: WatchOptions) -> Result<WatchUpdate> {
        if notify_daemon::watch::Spec::sources(&options.sources).is_empty()
            || options.interval_ms > 86_400_000
            || options.gemini_quiet_ms > 300_000
            || options.claude_quiet_ms > 300_000
        {
            return Err(DesktopError::new(
                "INVALID_REQUEST",
                "Invalid Watch options",
                false,
            ));
        }
        let mut watch = self.0.watch.lock().expect("desktop watch");
        watch.desired = Some(options);
        watch.next_attempt = None;
        Ok(self.watch_tick_locked(&mut watch))
    }

    pub fn watch_stop(&self) -> WatchUpdate {
        let mut watch = self.0.watch.lock().expect("desktop watch");
        watch.desired = None;
        watch.running = false;
        watch.last_error = None;
        watch.next_attempt = None;
        let reachable = self.unregister_watch();
        WatchUpdate {
            running: false,
            daemon_reachable: reachable,
            lines: vec!["[watch] stopped".into()],
        }
    }

    fn unregister_watch(&self) -> bool {
        self.profile()
            .request("UnregisterSession", json!({"session_id":self.0.session}))
            .and_then(successful)
            .is_ok()
    }

    pub fn notification_listener_ready(&self) {
        self.0.notifications_ready.store(true, Ordering::Release);
    }

    pub fn desktop_notifications(&self) -> Vec<DesktopNotice> {
        if !cfg!(target_os = "macos") || !self.0.notifications_ready.load(Ordering::Acquire) {
            return Vec::new();
        }
        let profile = self.profile();
        let session_id = format!("{}-notifications", self.0.session);
        if profile
            .request(
                "RegisterSession",
                json!({"session_id":session_id,"lease_ms":12000,"native_desktop":true}),
            )
            .and_then(successful)
            .is_err()
        {
            return Vec::new();
        }
        profile
            .request("TakeDesktopNotifications", json!({"session_id":session_id}))
            .and_then(successful)
            .ok()
            .and_then(|mut response| serde_json::from_value(response["notices"].take()).ok())
            .unwrap_or_default()
    }

    pub fn close(&self) {
        self.watch_stop();
        if self.0.notifications_ready.swap(false, Ordering::AcqRel) && cfg!(target_os = "macos") {
            let _ = self.profile().request(
                "UnregisterSession",
                json!({"session_id":format!("{}-notifications",self.0.session)}),
            );
        }
    }

    pub fn watch_tick(&self) -> WatchUpdate {
        let mut watch = self.0.watch.lock().expect("desktop watch");
        self.watch_tick_locked(&mut watch)
    }

    fn watch_tick_locked(&self, watch: &mut WatchSession) -> WatchUpdate {
        let mut lines = Vec::new();
        if let Some(options) = &watch.desired {
            if watch
                .next_attempt
                .is_none_or(|deadline| Instant::now() >= deadline)
            {
                watch.next_attempt = Some(Instant::now() + Duration::from_secs(3));
                match self.register_watch(options) {
                    Ok(()) => {
                        if !watch.running {
                            lines.push("[watch] started".into());
                        }
                        watch.running = true;
                        watch.last_error = None;
                    }
                    Err(error) => {
                        if watch.last_error != Some(error.code) {
                            lines.push(format!("[watch] failed to start: {}", error.message));
                        }
                        watch.running = false;
                        watch.last_error = Some(error.code);
                    }
                }
            }
            if watch.running {
                lines.extend(watch.cursor.read(self.0.paths.latest_log()));
            }
        }
        WatchUpdate {
            running: watch.running,
            daemon_reachable: watch.last_error.is_none(),
            lines,
        }
    }

    fn register_watch(&self, options: &WatchOptions) -> Result<()> {
        let profile = self.profile();
        let payload = json!({"session_id":self.0.session,"lease_ms":12000,"watch":{
            "sources":notify_daemon::watch::Spec::sources(&options.sources),"interval_ms":options.interval_ms,
            "gemini_quiet_ms":options.gemini_quiet_ms,"claude_quiet_ms":options.claude_quiet_ms}});
        let result = profile.request("RegisterSession", payload.clone());
        let reply = match result {
            Err(error) if unavailable(&error) && !profile.locked().map_err(DesktopError::io)? => {
                profile.start().map_err(DesktopError::io)?;
                profile
                    .request("RegisterSession", payload)
                    .map_err(DesktopError::io)?
            }
            result => result.map_err(DesktopError::io)?,
        };
        successful(reply).map_err(DesktopError::io)?;
        Ok(())
    }

    pub fn notification_test(&self, request: NotifyTest) -> Result<TestResult> {
        if request.title.len() > 4096
            || !request.duration_minutes.is_finite()
            || request.duration_minutes < 0.0
        {
            return Err(DesktopError::new(
                "INVALID_REQUEST",
                "Invalid test notification",
                false,
            ));
        }
        let task = Task {
            title: request.title,
            duration_ms: Some((request.duration_minutes * 60000.0) as u64),
            ..Task::default()
        };
        self.deliver_test(request.source, task)
    }

    fn deliver_test(&self, source: SourceId, task: Task) -> Result<TestResult> {
        let profile = self.profile();
        let mut event = Event::new(
            source.as_str(),
            "desktop-test",
            Origin::Cli,
            EventKind::TaskCompleted(task),
        );
        event.cwd = Some(profile.paths.cwd.clone());
        let note = Session::default()
            .apply(&event)
            .expect("complete test notification");
        let desktop = Arc::new(Mutex::new(None));
        let desktop_sink = cfg!(target_os = "macos").then(|| {
            let desktop = desktop.clone();
            Arc::new(move |notice| {
                *desktop.lock().expect("native notice") = Some(notice);
                true
            }) as DesktopSink
        });
        let ticket = notify_channels::submit(DeliveryRequest {
            state: Store::new(profile.paths.state()),
            settings: profile.settings,
            environment: profile.env,
            notification: note,
            force: true,
            skip_dedupe: true,
            native_bridge: false,
            desktop_sink,
        })
        .map_err(DesktopError::io)?;
        let report = ticket.wait().map_err(DesktopError::io)?;
        let native_desktop = desktop.lock().expect("native notice").take();
        Ok(TestResult {
            output: report.lines().join("\n"),
            native_desktop,
            report,
        })
    }

    pub fn telegram_check(&self) -> Value {
        let profile = self.profile();
        notify_channels::telegram_check(&profile.settings, &profile.env)
    }

    pub fn summary_test(&self, notify: bool) -> Result<(Value, Option<DesktopNotice>)> {
        let profile = self.profile();
        let mut summary = notify_channels::summary(
            &profile.settings,
            &profile.env,
            "Summary test",
            "测试 AI 摘要配置是否可用",
            "这是一段用于验证 AI 摘要是否真正返回内容的测试输出。",
        );
        if !notify {
            return Ok((summary, None));
        }
        let task = Task {
            title: if summary["ok"] == true {
                "AI 摘要测试成功"
            } else {
                "AI 摘要测试失败"
            }
            .into(),
            output: summary["summary"]
                .as_str()
                .or_else(|| summary["error"].as_str())
                .unwrap_or_default()
                .into(),
            skip_summary: true,
            ..Task::default()
        };
        let report = self.deliver_test(SourceId::Claude, task)?;
        summary["notification"] = json!({"skipped":report.report.skipped,"reason":report.report.reason,"results":report.report.results});
        Ok((summary, report.native_desktop))
    }

    pub fn open(&self, target: OpenTarget) -> Result<OpenResult> {
        let (path, text, log_ready) = match target {
            OpenTarget::DataDir => {
                fs::create_dir_all(&self.0.paths.data_dir).map_err(DesktopError::io)?;
                (self.0.paths.data_dir.clone(), false, false)
            }
            OpenTarget::WatchLog => match self.0.paths.latest_log() {
                Some(file) => (file, true, true),
                None => {
                    fs::create_dir_all(&self.0.paths.data_dir).map_err(DesktopError::io)?;
                    (self.0.paths.data_dir.clone(), false, false)
                }
            },
            OpenTarget::HookSettings { source } => (
                adapter(source).settings_path(&self.source_context()),
                true,
                false,
            ),
            OpenTarget::ProjectLink { url } => {
                let url = allowed_url(&url).ok_or_else(|| {
                    DesktopError::new(
                        "INVALID_REQUEST",
                        "URL is outside known project links",
                        false,
                    )
                })?;
                open_link(url.as_str()).map_err(DesktopError::io)?;
                return Ok(OpenResult { log_ready: false });
            }
        };
        let path = path.canonicalize().map_err(DesktopError::io)?;
        open_file(&path, text).map_err(DesktopError::io)?;
        Ok(OpenResult { log_ready })
    }
}

fn hook_value(status: HookStatus) -> Value {
    let mut map = Map::from_iter([
        ("installed".into(), json!(status.installed)),
        ("settingsPath".into(), json!(status.settings_path)),
    ]);
    if let Some(enabled) = status.hooks_enabled {
        map.insert("hooksEnabled".into(), json!(enabled));
    }
    if let Some(Value::Object(details)) = status.details {
        map.extend(details);
    }
    Value::Object(map)
}

impl LogCursor {
    fn read(&mut self, path: Option<PathBuf>) -> Vec<String> {
        let Some(path) = path else {
            return Vec::new();
        };
        let outcome = (|| -> io::Result<Vec<String>> {
            let mut file = fs::File::open(&path)?;
            let len = file.metadata()?.len();
            if self.path.as_ref() != Some(&path) || self.offset > len {
                self.offset = len.saturating_sub(64 * 1024);
                self.path = Some(path);
            }
            file.seek(SeekFrom::Start(self.offset))?;
            let mut bytes = Vec::new();
            file.take(128 * 1024).read_to_end(&mut bytes)?;
            let Some(end) = bytes.iter().rposition(|byte| *byte == b'\n') else {
                if bytes.len() == 128 * 1024 {
                    self.offset += bytes.len() as u64;
                }
                return Ok(Vec::new());
            };
            self.offset += end as u64 + 1;
            Ok(String::from_utf8_lossy(&bytes[..end])
                .lines()
                .map(str::to_owned)
                .collect())
        })();
        outcome.unwrap_or_default()
    }
}

fn allowed_url(raw: &str) -> Option<url::Url> {
    let url = url::Url::parse(raw).ok()?;
    let path = url.path();
    (url.scheme() == "https"
        && url.host_str() == Some("github.com")
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && (matches!(
            path,
            "/wenxingyu/ai-cli-notify"
                | "/wenxingyu/ai-cli-notify/releases"
                | "/8liang"
                | "/8liang/herdr-ai-notify"
        ) || path.starts_with("/wenxingyu/ai-cli-notify/releases/tag/")))
    .then_some(url)
}

fn spawn_open(mut cmd: Command) -> io::Result<()> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

fn open_file(path: &Path, text: bool) -> io::Result<()> {
    let mut cmd;
    #[cfg(windows)]
    {
        cmd = Command::new(if text { "notepad.exe" } else { "explorer.exe" });
    }
    #[cfg(target_os = "macos")]
    {
        cmd = Command::new("/usr/bin/open");
        if text {
            cmd.arg("-t");
        }
        cmd.arg("--");
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = text;
        cmd = Command::new("xdg-open");
    }
    cmd.arg(path);
    spawn_open(cmd)
}

fn open_link(link: &str) -> io::Result<()> {
    let mut cmd;
    #[cfg(windows)]
    {
        cmd = Command::new("rundll32.exe");
        cmd.arg("url.dll,FileProtocolHandler");
    }
    #[cfg(target_os = "macos")]
    {
        cmd = Command::new("/usr/bin/open");
        cmd.arg("--");
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        cmd = Command::new("xdg-open");
    }
    cmd.arg(link);
    spawn_open(cmd)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Write, net::TcpListener};

    struct Sandbox(tempfile::TempDir, DesktopService);

    impl Sandbox {
        fn new(runtime: PathBuf) -> Self {
            let root = tempfile::Builder::new()
                .prefix("p6 profile 测试 ")
                .tempdir()
                .unwrap();
            let env = Environment::default();
            let paths = Paths::resolve(
                root.path().into(),
                runtime,
                root.path().into(),
                &env,
                cfg!(target_os = "macos"),
            );
            Self(root, DesktopService::new(paths, env))
        }
        fn quiet_channels(&self, url: Option<&str>) {
            let profile = self.1.profile();
            Settings::save_patch(&profile.paths, &profile.env, Some(json!({"channels":{
                "webhook":{"enabled":url.is_some(),"urls":url.into_iter().collect::<Vec<_>>()},
                "desktop":{"enabled":false},"sound":{"enabled":false},"email":{"enabled":false},"gotify":{"enabled":false},"telegram":{"enabled":false}
            }}))).unwrap();
        }
    }

    fn runtime() -> PathBuf {
        let exe = std::env::current_exe().unwrap();
        let binary = if cfg!(windows) {
            "ai-reminder.exe"
        } else {
            "ai-reminder"
        };
        let staged = exe.parent().unwrap().parent().unwrap().join(binary);
        assert!(
            staged.is_file(),
            "prepare the bundled Rust runtime before desktop tests: {staged:?}"
        );
        staged
    }

    #[test]
    fn revision_conflict_keeps_cli_changes_and_unknown_fields() {
        let sandbox = Sandbox::new(PathBuf::from("unused"));
        let service = &sandbox.1;
        let before = service.config().unwrap();
        assert_eq!(before.revision, "missing");
        let first = service
            .config_patch(ConfigPatch {
                revision: before.revision,
                patch: json!({"ui":{"language":"en","future":true}}),
            })
            .unwrap();
        assert_eq!(first.status, "saved");
        let profile = service.profile();
        Settings::save_patch(
            &profile.paths,
            &profile.env,
            Some(json!({"summary":{"enabled":true}})),
        )
        .unwrap();
        let changes = json!({"ui":{"closeBehavior":"tray"}});
        let conflict = service
            .config_patch(ConfigPatch {
                revision: first.snapshot.revision,
                patch: changes.clone(),
            })
            .unwrap();
        assert_eq!(conflict.status, "conflict");
        let saved = service
            .config_patch(ConfigPatch {
                revision: conflict.snapshot.revision,
                patch: changes,
            })
            .unwrap();
        assert_eq!(saved.snapshot.config["summary"]["enabled"], true);
        assert_eq!(saved.snapshot.config["ui"]["future"], true);
        assert_eq!(saved.snapshot.config["ui"]["closeBehavior"], "tray");
        assert!(profile.paths.data_dir.join("settings.json.bak").is_file());
        assert!(service
            .config_patch(ConfigPatch {
                revision: saved.snapshot.revision,
                patch: json!({"daemon":{"watchSources":"all"}})
            })
            .is_err());
    }

    #[test]
    fn hook_status_refreshes_after_mutations_and_preserves_foreign_configuration() {
        let sandbox = Sandbox::new(runtime());
        let service = &sandbox.1;
        let path = sandbox.0.path().join(".codex/hooks.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, br#"{"hooks":{},"existing":"kept"}"#).unwrap();
        assert_eq!(
            service.hooks_status(Some(SourceId::Codex))["codex"]["installed"],
            false
        );
        assert!(service
            .hook_preview(SourceId::Codex)
            .unwrap()
            .contains("ai-reminder"));
        assert!(service.hook_action(HookAction::Install, SourceId::Codex).ok);
        assert_eq!(
            service.hooks_status(Some(SourceId::Codex))["codex"]["installed"],
            true
        );
        assert!(
            service
                .hook_action(HookAction::Uninstall, SourceId::Codex)
                .ok
        );
        assert_eq!(
            service.hooks_status(Some(SourceId::Codex))["codex"]["installed"],
            false
        );
        let user: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(user["existing"], "kept");
    }

    #[test]
    fn channel_test_uses_the_same_rust_delivery_engine() {
        let sandbox = Sandbox::new(PathBuf::from("unused"));
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        sandbox.quiet_channels(Some(&format!(
            "http://{}/test",
            server.local_addr().unwrap()
        )));
        let responder = std::thread::spawn(move || {
            let until = Instant::now() + Duration::from_secs(4);
            let mut stream = loop {
                if let Ok((stream, _)) = server.accept() {
                    break stream;
                }
                assert!(Instant::now() < until);
                std::thread::sleep(Duration::from_millis(10));
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut bytes = Vec::new();
            while !bytes
                .windows(b"desktop fixture".len())
                .any(|part| part == b"desktop fixture")
            {
                let mut buffer = [0; 1024];
                let read = stream.read(&mut buffer).unwrap();
                assert!(read > 0 && bytes.len() < 8192);
                bytes.extend_from_slice(&buffer[..read]);
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                .unwrap();
        });
        let result = sandbox
            .1
            .notification_test(NotifyTest {
                source: SourceId::Claude,
                title: "desktop fixture".into(),
                duration_minutes: 2.0,
            })
            .unwrap();
        assert!(result.output.contains("OK webhook"), "{}", result.output);
        responder.join().unwrap();
    }

    #[test]
    fn desktop_watch_recovers_and_only_releases_its_own_lease() {
        let sandbox = Sandbox::new(runtime());
        sandbox.quiet_channels(None);
        let service = &sandbox.1;
        let profile = service.profile();
        struct Stop(Profile);
        impl Drop for Stop {
            fn drop(&mut self) {
                let _ = self.0.stop();
            }
        }
        let _stop = Stop(profile.clone());
        let options = WatchOptions {
            sources: "gemini".into(),
            interval_ms: 1000,
            gemini_quiet_ms: 3000,
            claude_quiet_ms: 60000,
        };
        assert!(service.watch_start(options.clone()).unwrap().running);
        successful(
            profile
                .request(
                    "RegisterSession",
                    json!({"session_id":"other-owner","watch":{"sources":["gemini"]}}),
                )
                .unwrap(),
        )
        .unwrap();
        let status = || successful(profile.request("WatchStatus", Value::Null).unwrap()).unwrap();
        assert_eq!(status()["registrations"], 2);
        assert!(!service.watch_stop().running);
        assert_eq!(status()["registrations"], 1);
        assert!(service.watch_start(options).unwrap().running);
        assert_eq!(profile.stop().unwrap()["running"], false);
        service.0.watch.lock().unwrap().next_attempt = None;
        assert!(service.watch_tick().running);
        assert_eq!(status()["registrations"], 1);
    }

    #[test]
    fn missing_daemon_binary_is_reported_with_watch_stopped() {
        let root = tempfile::tempdir().unwrap();
        let sandbox = Sandbox::new(root.path().join("missing-runtime"));
        let result = sandbox
            .1
            .watch_start(WatchOptions {
                sources: "all".into(),
                interval_ms: 1000,
                gemini_quiet_ms: 3000,
                claude_quiet_ms: 60000,
            })
            .unwrap();
        assert!(!result.running && !result.daemon_reachable);
        assert!(result.lines[0].contains("failed to start"));
    }

    #[test]
    fn file_open_permission_does_not_allow_arbitrary_urls() {
        for url in [
            "https://github.com/wenxingyu/ai-cli-notify",
            "https://github.com/wenxingyu/ai-cli-notify/releases",
            "https://github.com/wenxingyu/ai-cli-notify/releases/tag/v2.21.0",
        ] {
            assert!(allowed_url(url).is_some());
        }
        for url in [
            "file:///C:/Windows",
            "https://github.com.evil.test/8liang",
            "http://github.com/8liang",
            "https://github.com/other/project",
            "https://github.com/ZekerTop/ai-cli-complete-notify/releases/tag/v2.21.0",
            "https://user@github.com/8liang",
        ] {
            assert!(allowed_url(url).is_none());
        }
    }
}
