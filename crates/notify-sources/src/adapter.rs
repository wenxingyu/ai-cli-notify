use crate::{config, Error, Event, HookCall, HookEvent, Result, SourceId};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::env;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Windows,
    Macos,
    Linux,
}

impl Platform {
    pub const fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::Macos
        } else {
            Self::Linux
        }
    }
}

#[derive(Clone, Debug, Default)]
pub enum Transport {
    #[default]
    Standalone,
    Daemon(PathBuf),
}

#[derive(Clone, Debug)]
pub struct InstallContext {
    pub home: PathBuf,
    pub data_dir: PathBuf,
    pub executable: PathBuf,
    pub platform: Platform,
    pub transport: Transport,
    pub overrides: BTreeMap<String, PathBuf>,
}

impl InstallContext {
    pub fn from_environment() -> Result<Self> {
        let home = if cfg!(windows) {
            env::var_os("USERPROFILE").or_else(|| env::var_os("HOME"))
        } else {
            env::var_os("HOME")
        }
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| Error::Invalid("no home directory".into()))?;
        let data_dir = [
            "AI_CLI_COMPLETE_NOTIFY_DATA_DIR",
            "AICLI_COMPLETE_NOTIFY_DATA_DIR",
            "TASKPULSE_DATA_DIR",
            "AI_REMINDER_DATA_DIR",
        ]
        .iter()
        .find_map(|key| env_path(key))
        .or_else(|| env_path("APPDATA").map(|p| p.join("ai-cli-complete-notify")))
        .unwrap_or_else(|| home.join(".ai-cli-complete-notify"));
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
        .filter_map(|key| env_path(key).map(|path| (key.to_owned(), path)))
        .collect();
        Ok(Self {
            home,
            data_dir,
            executable: env::current_exe()?,
            platform: Platform::current(),
            transport: Transport::Standalone,
            overrides,
        })
    }

    pub(crate) fn root(&self, variable: &str, default: &str) -> PathBuf {
        self.overrides
            .get(variable)
            .cloned()
            .unwrap_or_else(|| self.home.join(default))
    }

    pub(crate) fn program(&self) -> Result<String> {
        if !self.executable.is_absolute() && !absolute_on(&self.executable, self.platform) {
            return Err(Error::Invalid(
                "hook executable must be an absolute path".into(),
            ));
        }
        if self
            .executable
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("js"))
        {
            return Err(Error::Invalid(
                "hook executable must be a native executable".into(),
            ));
        }
        self.executable
            .to_str()
            .map(str::to_owned)
            .ok_or_else(|| Error::Invalid("hook executable path must be Unicode".into()))
    }

    pub(crate) fn arguments(&self, source: SourceId, extra: &[&str]) -> Result<Vec<String>> {
        if !absolute_on(&self.data_dir, self.platform) {
            return Err(Error::Invalid(
                "hook data directory must be absolute".into(),
            ));
        }
        let mut args = vec![
            "notify".into(),
            "--source".into(),
            source.to_string(),
            "--from-hook".into(),
        ];
        args.extend(extra.iter().map(|part| String::from(*part)));
        args.push("--data-dir".into());
        args.push(path_string(&self.data_dir)?);
        if let Transport::Daemon(path) = &self.transport {
            if self.platform == Platform::Windows
                && !path.to_string_lossy().starts_with(r"\\.\pipe\")
                || self.platform != Platform::Windows && !path.is_absolute()
            {
                return Err(Error::Invalid(
                    "hook daemon endpoint must be an absolute local IPC address".into(),
                ));
            }
            args.extend(["--daemon-endpoint".into(), path_string(path)?]);
        }
        Ok(args)
    }

    pub(crate) fn command(&self, source: SourceId, extra: &[&str]) -> Result<String> {
        let mut command = quote(&self.program()?, self.platform)?;
        for arg in self.arguments(source, extra)? {
            command.push(' ');
            if arg.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                command.push_str(&arg);
            } else {
                command.push_str(&quote(&arg, self.platform)?);
            }
        }
        Ok(command)
    }
}

pub(crate) fn path_string(path: &Path) -> Result<String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| Error::Invalid("path must be Unicode".into()))
}

fn env_path(key: &str) -> Option<PathBuf> {
    let value = env::var(key).ok()?;
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    if key == "DSH_HOME" && (value == "~" || value.starts_with("~/") || value.starts_with("~\\")) {
        return Some(PathBuf::from(value));
    }
    Some(std::path::absolute(value).unwrap_or_else(|_| PathBuf::from(value)))
}

pub(crate) fn absolute_on(path: &Path, platform: Platform) -> bool {
    if path.is_absolute() {
        return true;
    }
    let s = path.to_string_lossy();
    platform == Platform::Windows
        && (s.starts_with("\\\\")
            || s.as_bytes()
                .get(1..3)
                .is_some_and(|p| p == b":\\" || p == b":/"))
}

pub(crate) fn quote(value: &str, platform: Platform) -> Result<String> {
    if value.contains(['\r', '\n', '\0'])
        || (platform == Platform::Windows && value.contains(['"', '%', '!']))
    {
        return Err(Error::Invalid(
            "unsafe characters in hook command argument for this shell".into(),
        ));
    }
    if platform == Platform::Windows {
        Ok(format!("\"{value}\""))
    } else {
        Ok(format!("'{}'", value.replace('\'', "'\\''")))
    }
}

// Accept the restricted syntax emitted by this installer and the legacy installer.
pub(crate) fn split_command(command: &str) -> Option<Vec<String>> {
    let mut args = Vec::new();
    let mut word = String::new();
    let mut quoted = None;
    let mut in_word = false;
    let mut chars = command.chars().peekable();
    while let Some(ch) = chars.next() {
        if let Some(delimiter) = quoted {
            if ch == delimiter {
                quoted = None;
            } else {
                word.push(ch);
            }
        } else if ch == '\'' || ch == '"' {
            quoted = Some(ch);
            in_word = true;
        } else if ch == '\\' && chars.peek() == Some(&'\'') {
            word.push(chars.next()?);
            in_word = true;
        } else if ch.is_whitespace() {
            if in_word {
                args.push(std::mem::take(&mut word));
                in_word = false;
            }
        } else if ch.is_ascii_alphanumeric()
            || matches!(ch, '-' | '_' | '.' | '/' | '\\' | ':' | '=')
        {
            word.push(ch);
            in_word = true;
        } else {
            return None;
        }
    }
    if quoted.is_some() {
        return None;
    }
    if in_word {
        args.push(word);
    }
    Some(args)
}

fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

pub(crate) fn owned_argv(argv: &[String], source: SourceId, ctx: &InstallContext) -> bool {
    let Some(first) = argv.first() else {
        return false;
    };
    let name = file_name(first);
    let is_node = matches!(name.to_ascii_lowercase().as_str(), "node" | "node.exe");
    let args = if is_node {
        let Some(script) = argv.get(1) else {
            return false;
        };
        if !matches!(
            file_name(script),
            "ai-reminder.js" | "ai-cli-complete-notify.js"
        ) || !absolute_on(Path::new(script), ctx.platform)
        {
            return false;
        }
        &argv[2..]
    } else {
        let own_name = matches!(
            name,
            "notify-hook"
                | "notify-hook.exe"
                | "ai-reminder"
                | "ai-reminder.exe"
                | "ai-cli-complete-notify"
                | "ai-cli-complete-notify.exe"
        );
        if (!own_name && ctx.executable.to_str() != Some(first.as_str()))
            || !absolute_on(Path::new(first), ctx.platform)
        {
            return false;
        }
        &argv[1..]
    };
    if args.first().map(String::as_str) != Some("notify") {
        return false;
    }
    let mut source_matches = false;
    let mut from_hook = false;
    let mut rest = args[1..].iter();
    while let Some(flag) = rest.next() {
        match flag.as_str() {
            "--from-hook" if !from_hook => from_hook = true,
            "--source" if !source_matches => {
                if rest.next().map(String::as_str) != Some(source.as_str()) {
                    return false;
                }
                source_matches = true;
            }
            "--force"
                if matches!(
                    source,
                    SourceId::Claude | SourceId::Gemini | SourceId::Opencode | SourceId::Herdr
                ) => {}
            "--data-dir" | "--daemon-endpoint" if !is_node => {
                if rest
                    .next()
                    .is_none_or(|arg| !absolute_on(Path::new(arg), ctx.platform))
                {
                    return false;
                }
            }
            "--antigravity-event" if source == SourceId::Antigravity => {
                if !matches!(rest.next().map(String::as_str), Some("start" | "stop")) {
                    return false;
                }
            }
            eq if eq.strip_prefix("--source=") == Some(source.as_str()) && !source_matches => {
                source_matches = true
            }
            _ => return false,
        }
    }
    source_matches && from_hook
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Installation {
    pub detected: bool,
    pub executable_path: Option<PathBuf>,
    pub settings_path: PathBuf,
}

#[derive(Clone, Debug)]
pub enum Configuration {
    Missing,
    Json(Value),
    Text(String),
    Bundle(Vec<PathBuf>),
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HookStatus {
    pub installed: bool,
    pub settings_path: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hooks_enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

impl HookStatus {
    pub(crate) fn new(path: PathBuf, installed: bool) -> Self {
        Self {
            installed,
            settings_path: path,
            hooks_enabled: None,
            details: None,
        }
    }
}

pub trait SourceAdapter: Sync {
    fn source_id(&self) -> SourceId;
    fn settings_path(&self, context: &InstallContext) -> PathBuf;
    fn executables(&self) -> &[&str];

    fn detect_installation(&self, context: &InstallContext) -> Result<Installation> {
        let settings_path = self.settings_path(context);
        let executable_path = find_executable(self.executables(), context.platform);
        Ok(Installation {
            detected: executable_path.is_some() || settings_path.is_file(),
            executable_path,
            settings_path,
        })
    }

    fn read_configuration(&self, context: &InstallContext) -> Result<Configuration> {
        Ok(config::read_json(&self.settings_path(context))?
            .map_or(Configuration::Missing, Configuration::Json))
    }

    fn install_hooks(&self, context: &InstallContext) -> Result<HookStatus>;
    fn uninstall_hooks(&self, context: &InstallContext) -> Result<HookStatus>;
    fn hook_status(&self, context: &InstallContext) -> Result<HookStatus>;
    fn preview_hooks(&self, context: &InstallContext) -> Result<String>;
    fn parse_hook_event(&self, call: HookCall) -> Result<Option<HookEvent>>;
    fn normalize_event(&self, event: HookEvent, context: &InstallContext) -> Result<Option<Event>>;

    fn hook_response(&self, _antigravity_event: Option<&str>) -> Option<&'static str> {
        match self.source_id() {
            SourceId::Codex | SourceId::Gemini | SourceId::Deepseek => Some("{}"),
            _ => None,
        }
    }
}

pub(crate) fn find_executable(names: &[&str], platform: Platform) -> Option<PathBuf> {
    let paths = env::var_os("PATH")?;
    for directory in env::split_paths(&paths) {
        for name in names {
            for candidate in if platform == Platform::Windows {
                vec![
                    directory.join(format!("{name}.exe")),
                    directory.join(format!("{name}.cmd")),
                    directory.join(name),
                ]
            } else {
                vec![directory.join(name)]
            } {
                if is_executable(&candidate) {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

pub(crate) fn is_executable(path: &Path) -> bool {
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

pub(crate) fn require_object(call: &HookCall) -> Result<()> {
    if !call.json.is_object() {
        return Err(Error::Invalid("hook input must be a JSON object".into()));
    }
    Ok(())
}

pub(crate) fn hook_event(source: SourceId, call: HookCall, name: &str) -> Option<HookEvent> {
    Some(HookEvent {
        source,
        name: name.into(),
        call,
    })
}

pub(crate) fn pretty(value: Value) -> Result<String> {
    Ok(serde_json::to_string_pretty(&value)?)
}

pub(crate) fn command_hook(command: String) -> Value {
    json!({"type": "command", "command": command})
}

pub fn adapter(id: SourceId) -> &'static dyn SourceAdapter {
    adapters()
        .find(|source| source.source_id() == id)
        .expect("every SourceId is registered")
}

pub fn adapters() -> impl Iterator<Item = &'static dyn SourceAdapter> {
    [
        &crate::adapters::claude::Claude as &dyn SourceAdapter,
        &crate::adapters::codex::Codex,
        &crate::adapters::gemini::Gemini,
        &crate::adapters::opencode::Opencode,
        &crate::adapters::zcode::Zcode,
        &crate::adapters::deepseek::Deepseek,
        &crate::adapters::grok::Grok,
        &crate::adapters::antigravity::Antigravity,
        &crate::adapters::herdr::Herdr,
    ]
    .into_iter()
}
