mod env;
mod paths;

pub use env::{CredentialSource, Environment, DATA_KEYS, ENV_KEYS};
pub use paths::{is_watch_log, EnvStatus, Paths};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{io, path::PathBuf};

const LIMIT: u64 = 16 * 1024 * 1024;
const DEFAULT: &str = include_str!("../../../tests/fixtures/config/settings-defaults.json");
pub const CHANNELS: [&str; 6] = ["desktop", "sound", "telegram", "webhook", "email", "gotify"];

#[derive(Clone)]
pub struct Settings {
    value: Value,
    pub warning: Option<String>,
}

/// Typed view over `ui` settings used by runtime policy and platform code.
/// The underlying JSON stays available for patching and unknown extensions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UiSettings {
    pub language: Option<String>,
    pub theme: Option<String>,
    pub watch_only: bool,
    pub confirm_alert_enabled: bool,
    pub watch_log_retention_days: u64,
    pub auto_focus_on_notify: bool,
    pub focus_target: Option<String>,
    pub force_maximize_on_focus: bool,
}

impl UiSettings {
    pub fn english(&self) -> bool {
        self.language
            .as_deref()
            .is_some_and(|lang| lang.to_ascii_lowercase().starts_with("en"))
    }
    pub fn theme_card(&self) -> Option<&str> {
        self.theme
            .as_deref()
            .map(str::trim)
            .filter(|theme| !theme.is_empty())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DaemonSettings {
    pub mode: Option<String>,
    pub standalone_fallback: bool,
    pub watch_sources: Option<String>,
}

impl Default for DaemonSettings {
    fn default() -> Self {
        Self {
            mode: None,
            standalone_fallback: true,
            watch_sources: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WebhookSettings {
    pub use_feishu_card: bool,
    pub use_feishu_card_env: String,
    pub include_output_when_summary: bool,
    pub include_output_when_summary_env: String,
    pub output_max_length: Option<f64>,
    pub output_max_length_env: String,
    pub card_template_path: Option<String>,
    pub ding_talk_text: bool,
    pub delivery_timeout_ms: Option<f64>,
    pub timeout_ms: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TelegramSettings {
    pub bot_token: Option<String>,
    pub chat_id: Option<String>,
    pub bot_token_env: String,
    pub chat_id_env: String,
    pub proxy_url: Option<String>,
    pub proxy_env_candidates: Vec<String>,
    pub api_url: Option<String>,
    pub timeout_ms: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EmailSettings {
    pub host: Option<String>,
    pub host_env: String,
    pub port: Option<u16>,
    pub port_env: String,
    pub secure: Option<bool>,
    pub secure_env: String,
    pub user: Option<String>,
    pub user_env: String,
    pub pass: Option<String>,
    pub pass_env: String,
    pub from: Option<String>,
    pub from_env: String,
    pub to: Option<String>,
    pub to_env: String,
    pub start_tls: Option<String>,
    pub timeout_ms: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GotifySettings {
    pub url: Option<String>,
    pub url_env: String,
    pub app_token: Option<String>,
    pub app_token_env: String,
    pub complete_priority: i64,
    pub confirm_priority: i64,
    pub error_priority: i64,
    pub timeout_ms: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DesktopSettings {
    pub balloon_ms: Option<f64>,
    pub app_user_model_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SoundSettings {
    pub volume: Option<f64>,
    pub fallback_beep: bool,
    pub use_custom: bool,
    pub custom_path: Option<String>,
    pub tts: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SummarySettings {
    pub enabled: bool,
    pub provider: Option<String>,
    pub api_url: Option<String>,
    pub api_key: Option<String>,
    pub model: Option<String>,
    pub prompt: Option<String>,
    pub timeout_ms: Option<f64>,
    pub max_tokens: Option<f64>,
    pub delivery_budget_ms: u64,
}

fn env_name(channel: &Value, key: &str, default: &str) -> String {
    string(&channel[key]).unwrap_or(default).to_owned()
}

#[derive(serde::Serialize)]
pub struct Snapshot {
    pub revision: String,
    pub config: Value,
}

pub enum Edit {
    Saved(Snapshot),
    Conflict(Snapshot),
}

impl Settings {
    pub fn snapshot(paths: &Paths, env: &Environment) -> io::Result<Snapshot> {
        Ok(load_raw(paths)?.snapshot(env))
    }

    /// Apply a recursive desktop patch against a disk revision, preserving fields
    /// edited concurrently by CLI or other clients outside the patch.
    pub fn edit(
        paths: &Paths,
        env: &Environment,
        revision: &str,
        patch: Value,
    ) -> io::Result<Edit> {
        if !patch.is_object() {
            return Err(notify_storage::invalid("config patch must be an object"));
        }
        let _lock = notify_storage::lock(&notify_storage::sibling(&paths.settings(), ".lock")?)?;
        let raw = load_raw(paths)?;
        if raw.revision() != revision {
            return Ok(Edit::Conflict(raw.snapshot(env)));
        }
        let mut value = if raw.bytes.is_none() {
            json!({"version":2})
        } else if raw.value["version"] == 2 {
            raw.value.clone()
        } else {
            normalize(&raw.value)
        };
        merge(&mut value, &patch);
        let encoded = publish_config(paths, raw, &value)?;
        Ok(Edit::Saved(Snapshot {
            revision: revision_of(Some(&encoded)),
            config: effective(&value, env),
        }))
    }

    pub fn load(paths: &Paths, env: &Environment) -> Self {
        match load_raw(paths) {
            Ok(raw) => Self {
                value: effective(&raw.value, env),
                warning: None,
            },
            Err(error) => Self {
                value: effective(&Value::Null, env),
                warning: Some(error.to_string()),
            },
        }
    }

    /// A scoped read-modify-write. A None patch explicitly migrates settings on disk.
    pub fn save_patch(paths: &Paths, env: &Environment, patch: Option<Value>) -> io::Result<Self> {
        let dest = paths.settings();
        let _lock = notify_storage::lock(&notify_storage::sibling(&dest, ".lock")?)?;
        let raw = load_raw(paths)?;
        let mut normalized = if patch.is_some() {
            effective(&raw.value, env)
        } else {
            normalize(&raw.value)
        };
        if let Some(patch) = patch {
            let map = patch
                .as_object()
                .ok_or_else(|| notify_storage::invalid("config patch must be a JSON object"))?;
            let defaults: Value = serde_json::from_str(DEFAULT).expect("checked-in P0 defaults");
            let target = normalized.as_object_mut().expect("normalized object");
            for (key, patch_value) in map {
                let mut patch_value = patch_value.clone();
                if let Some(previous) = target.get(key) {
                    preserve_extensions(previous, &mut patch_value, &defaults[key]);
                }
                target.insert(key.clone(), patch_value);
            }
            normalized = normalize(&normalized);
        }
        publish_config(paths, raw, &normalized)?;
        Ok(Self {
            value: normalized,
            warning: None,
        })
    }

    pub fn value(&self) -> &Value {
        &self.value
    }
    pub fn ui(&self) -> UiSettings {
        let ui = &self.value["ui"];
        let mode = &ui["notificationMode"];
        UiSettings {
            language: ui["language"].as_str().map(str::to_owned),
            theme: ui["theme"].as_str().map(str::to_owned),
            watch_only: truthy(mode) && mode != "hooks",
            confirm_alert_enabled: ui["confirmAlert"]["enabled"].as_bool() == Some(true),
            watch_log_retention_days: ui["watchLogRetentionDays"].as_u64().unwrap_or(7).max(1),
            auto_focus_on_notify: ui["autoFocusOnNotify"].as_bool() == Some(true),
            focus_target: ui["focusTarget"].as_str().map(str::to_owned),
            force_maximize_on_focus: ui["forceMaximizeOnFocus"].as_bool() == Some(true),
        }
    }
    pub fn daemon(&self) -> DaemonSettings {
        let daemon = &self.value["daemon"];
        DaemonSettings {
            mode: daemon["mode"].as_str().map(str::to_owned),
            standalone_fallback: daemon["standaloneFallback"].as_bool() != Some(false),
            watch_sources: daemon["watchSources"].as_str().map(str::to_owned),
        }
    }
    pub fn summary_delivery_budget_ms(&self) -> u64 {
        number(&self.value["summary"]["deliveryBudgetMs"])
            .unwrap_or(0.0)
            .clamp(0.0, 30_000.0) as u64
    }
    pub fn webhook(&self) -> WebhookSettings {
        let channel = &self.value["channels"]["webhook"];
        WebhookSettings {
            use_feishu_card: truthy(&channel["useFeishuCard"]),
            use_feishu_card_env: env_name(channel, "useFeishuCardEnv", "WEBHOOK_USE_FEISHU_CARD"),
            include_output_when_summary: truthy(&channel["includeOutputWhenSummary"]),
            include_output_when_summary_env: env_name(
                channel,
                "includeOutputWhenSummaryEnv",
                "WEBHOOK_INCLUDE_OUTPUT_WHEN_SUMMARY",
            ),
            output_max_length: number(&channel["outputMaxLength"]),
            output_max_length_env: env_name(
                channel,
                "outputMaxLengthEnv",
                "WEBHOOK_OUTPUT_MAX_LENGTH",
            ),
            card_template_path: string(&channel["cardTemplatePath"]).map(str::to_owned),
            ding_talk_text: channel["dingTalkFormat"] == "text",
            delivery_timeout_ms: number(&channel["deliveryTimeoutMs"]),
            timeout_ms: number(&channel["timeoutMs"]),
        }
    }
    pub fn telegram(&self) -> TelegramSettings {
        let channel = &self.value["channels"]["telegram"];
        TelegramSettings {
            bot_token: string(&channel["botToken"]).map(str::to_owned),
            chat_id: string(&channel["chatId"]).map(str::to_owned),
            bot_token_env: env_name(channel, "botTokenEnv", "TELEGRAM_BOT_TOKEN"),
            chat_id_env: env_name(channel, "chatIdEnv", "TELEGRAM_CHAT_ID"),
            proxy_url: string(&channel["proxyUrl"]).map(str::to_owned),
            proxy_env_candidates: channel["proxyEnvCandidates"]
                .as_array()
                .map(|names| {
                    names
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
            api_url: string(&channel["apiUrl"]).map(str::to_owned),
            timeout_ms: number(&channel["timeoutMs"]),
        }
    }
    pub fn email(&self) -> EmailSettings {
        let channel = &self.value["channels"]["email"];
        EmailSettings {
            host: string(&channel["host"]).map(str::to_owned),
            host_env: env_name(channel, "hostEnv", "EMAIL_HOST"),
            port: number(&channel["port"]).map(|port| port as u16),
            port_env: env_name(channel, "portEnv", "EMAIL_PORT"),
            secure: channel["secure"].as_bool(),
            secure_env: env_name(channel, "secureEnv", "EMAIL_SECURE"),
            user: string(&channel["user"]).map(str::to_owned),
            user_env: env_name(channel, "userEnv", "EMAIL_USER"),
            pass: string(&channel["pass"]).map(str::to_owned),
            pass_env: env_name(channel, "passEnv", "EMAIL_PASS"),
            from: string(&channel["from"]).map(str::to_owned),
            from_env: env_name(channel, "fromEnv", "EMAIL_FROM"),
            to: string(&channel["to"]).map(str::to_owned),
            to_env: env_name(channel, "toEnv", "EMAIL_TO"),
            start_tls: channel["startTls"].as_str().map(str::to_owned),
            timeout_ms: number(&channel["timeoutMs"]),
        }
    }
    pub fn gotify(&self) -> GotifySettings {
        let channel = &self.value["channels"]["gotify"];
        let priority = &channel["priority"];
        GotifySettings {
            url: string(&channel["url"]).map(str::to_owned),
            url_env: env_name(channel, "urlEnv", "GOTIFY_URL"),
            app_token: string(&channel["appToken"]).map(str::to_owned),
            app_token_env: env_name(channel, "appTokenEnv", "GOTIFY_APP_TOKEN"),
            complete_priority: priority["complete"].as_i64().unwrap_or(5),
            confirm_priority: priority["confirm"].as_i64().unwrap_or(8),
            error_priority: priority["error"].as_i64().unwrap_or(10),
            timeout_ms: number(&channel["timeoutMs"]),
        }
    }
    pub fn desktop(&self) -> DesktopSettings {
        let channel = &self.value["channels"]["desktop"];
        DesktopSettings {
            balloon_ms: number(&channel["balloonMs"]),
            app_user_model_id: string(&channel["appUserModelId"]).map(str::to_owned),
        }
    }
    pub fn sound(&self) -> SoundSettings {
        let channel = &self.value["channels"]["sound"];
        SoundSettings {
            volume: number(&channel["volume"]),
            fallback_beep: truthy(&channel["fallbackBeep"]),
            use_custom: truthy(&channel["useCustom"]),
            custom_path: string(&channel["customPath"]).map(str::to_owned),
            tts: truthy(&channel["tts"]),
        }
    }
    pub fn summary(&self) -> SummarySettings {
        let summary = &self.value["summary"];
        SummarySettings {
            enabled: truthy(&summary["enabled"]),
            provider: string(&summary["provider"]).map(str::to_owned),
            api_url: string(&summary["apiUrl"]).map(str::to_owned),
            api_key: string(&summary["apiKey"]).map(str::to_owned),
            model: string(&summary["model"]).map(str::to_owned),
            prompt: string(&summary["prompt"]).map(str::to_owned),
            timeout_ms: number(&summary["timeoutMs"]),
            max_tokens: number(&summary["maxTokens"]),
            delivery_budget_ms: self.summary_delivery_budget_ms(),
        }
    }
    pub fn source(&self, source: &str) -> &Value {
        &self.value["sources"][source]
    }
    fn policy_source(&self, source: &str) -> &Value {
        let configured = self.source(source);
        if configured.is_null() {
            self.source("claude")
        } else {
            configured
        }
    }
    pub fn source_enabled(&self, source: &str) -> bool {
        truthy(&self.policy_source(source)["enabled"])
    }
    pub fn threshold_ms(&self, source: &str) -> u64 {
        (number(&self.policy_source(source)["minDurationMinutes"])
            .unwrap_or_default()
            .max(0.0)
            * 60_000.0) as u64
    }
    pub fn channel_enabled(&self, source: &str, channel: &str) -> bool {
        truthy(&self.value["channels"][channel]["enabled"])
            && truthy(&self.source(source)["channels"][channel])
    }
    pub fn watch_only(&self) -> bool {
        self.ui().watch_only
    }
    pub fn dedupe_ms(&self, env: &Environment) -> u64 {
        env.nonempty("NOTIFICATION_DEDUPE_MS")
            .and_then(|n| n.parse::<f64>().ok())
            .filter(|n| n.is_finite())
            .map(|n| n as u64)
            .unwrap_or(120_000)
            .max(30_000)
    }
    pub fn env_name<'a>(&'a self, channel: &str, config_key: &str, default: &'a str) -> &'a str {
        string(&self.value["channels"][channel][config_key]).unwrap_or(default)
    }
    pub fn channel_value(
        &self,
        env: &Environment,
        channel: &str,
        key: &str,
        env_key: &str,
        default: &str,
    ) -> String {
        env.nonempty(self.env_name(channel, env_key, default))
            .or_else(|| string(&self.value["channels"][channel][key]))
            .unwrap_or_default()
            .to_owned()
    }
    pub fn webhook_urls(&self, env: &Environment, source: &str) -> Vec<String> {
        let known = matches!(
            source.to_ascii_lowercase().as_str(),
            "claude"
                | "codex"
                | "gemini"
                | "opencode"
                | "zcode"
                | "deepseek"
                | "grok"
                | "antigravity"
        );
        let per_env = known
            .then(|| env.get(&format!("{}_WEBHOOK_URLS", source.to_ascii_uppercase())))
            .flatten();
        let global = &self.value["channels"]["webhook"];
        for urls in [
            split_urls(per_env),
            value_urls(&self.source(source)["webhookUrls"]),
            split_urls(env.get(self.env_name("webhook", "urlsEnv", "WEBHOOK_URLS"))),
            value_urls(&global["urls"]),
            split_urls(env.get(self.env_name("feishu", "webhookUrlEnv", "FEISHU_WEBHOOK_URL"))),
        ] {
            if !urls.is_empty() {
                return urls;
            }
        }
        Vec::new()
    }
}

fn split_urls(raw: Option<&str>) -> Vec<String> {
    stable_urls(raw.unwrap_or_default().split(','))
}
fn value_urls(value: &Value) -> Vec<String> {
    if let Some(list) = value.as_array() {
        stable_urls(list.iter().filter_map(Value::as_str))
    } else {
        split_urls(value.as_str())
    }
}
fn stable_urls<'a>(values: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    values
        .into_iter()
        .map(str::trim)
        .filter(|s| !s.is_empty() && seen.insert(*s))
        .map(str::to_owned)
        .collect()
}
struct Raw {
    value: Value,
    path: PathBuf,
    bytes: Option<Vec<u8>>,
}

impl Raw {
    fn revision(&self) -> String {
        revision_of(self.bytes.as_deref())
    }

    fn snapshot(&self, env: &Environment) -> Snapshot {
        Snapshot {
            revision: self.revision(),
            config: effective(&self.value, env),
        }
    }
}

fn revision_of(bytes: Option<&[u8]>) -> String {
    bytes.map_or_else(
        || "missing".to_owned(),
        |bytes| format!("{:x}", Sha256::digest(bytes)),
    )
}

fn publish_config(paths: &Paths, raw: Raw, normalized: &Value) -> io::Result<Vec<u8>> {
    let dest = paths.settings();
    if let Some(before) = raw.bytes {
        let suffix = if raw.path == dest {
            ".bak"
        } else {
            ".legacy.bak"
        };
        notify_storage::write(&notify_storage::sibling(&dest, suffix)?, &before)?;
    }
    let encoded = serde_json::to_vec_pretty(normalized).map_err(data_error)?;
    notify_storage::write(&dest, &encoded)?;
    Ok(encoded)
}
fn load_raw(paths: &Paths) -> io::Result<Raw> {
    let dest = paths.settings();
    for path in [&dest, &paths.legacy_config] {
        if let Some(raw) = notify_storage::read(path, LIMIT)? {
            return Ok(Raw {
                value: decode(&raw)?,
                path: path.clone(),
                bytes: Some(raw),
            });
        }
    }
    Ok(Raw {
        value: Value::Null,
        path: dest,
        bytes: None,
    })
}
fn data_error(error: impl std::fmt::Display) -> io::Error {
    notify_storage::invalid(error.to_string())
}

fn decode(raw: &[u8]) -> io::Result<Value> {
    let value = if raw.starts_with(&[0xff, 0xfe]) || raw.starts_with(&[0xfe, 0xff]) {
        let (pairs, remainder) = raw[2..].as_chunks::<2>();
        if !remainder.is_empty() {
            return Err(notify_storage::invalid("invalid UTF-16 settings length"));
        }
        let little = raw[0] == 0xff;
        let units: Vec<_> = pairs
            .iter()
            .map(|&b| {
                if little {
                    u16::from_le_bytes(b)
                } else {
                    u16::from_be_bytes(b)
                }
            })
            .collect();
        serde_json::from_str(
            String::from_utf16(&units)
                .map_err(data_error)?
                .trim_start_matches('\u{feff}'),
        )
    } else {
        serde_json::from_slice(raw.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(raw))
    };
    let value: Value = value.map_err(data_error)?;
    if !value.is_object() {
        return Err(notify_storage::invalid("settings must be a JSON object"));
    }
    Ok(value)
}

fn effective(raw: &Value, env: &Environment) -> Value {
    let mut config = normalize(raw);
    for (key, channels) in [
        (
            "NOTIFICATION_ENABLED",
            &["webhook", "telegram", "email", "gotify"][..],
        ),
        ("SOUND_ENABLED", &["sound"][..]),
    ] {
        if let Some(value) = env.get(key).and_then(bool_text) {
            for channel in channels {
                if !raw["channels"][*channel]["enabled"].is_boolean() {
                    set_nested(&mut config, &["channels", channel, "enabled"], json!(value));
                }
            }
        }
    }
    config
}

pub fn normalize(raw: &Value) -> Value {
    let mut config: Value = serde_json::from_str(DEFAULT).expect("checked-in P0 defaults");
    if raw.is_object() {
        merge(&mut config, raw);
    }
    config["version"] = json!(2);
    if raw["version"] == 2 {
        if raw["channels"].get("webhook").is_none() {
            if let Some(on) = raw["channels"]["feishu"]["enabled"].as_bool() {
                set_nested(&mut config, &["channels", "webhook", "enabled"], json!(on));
            }
        }
        let url = string(&raw["channels"]["feishu"]["webhookUrl"]);
        if value_urls(&config["channels"]["webhook"]["urls"]).is_empty() {
            if let Some(url) = url {
                set_nested(&mut config, &["channels", "webhook", "urls"], json!([url]));
            }
        }
        if let Some(sources) = raw["sources"].as_object() {
            for (name, source) in sources {
                if let Some(value) = source["channels"].get("feishu") {
                    set_nested(
                        &mut config,
                        &["sources", name, "channels", "webhook"],
                        value.clone(),
                    );
                }
            }
        }
        if number(&config["summary"]["timeoutMs"]) == Some(15_000.0) {
            set_nested(&mut config, &["summary", "timeoutMs"], json!(30_000));
        }
    } else {
        for (old, new) in [
            ("feishu", "webhook"),
            ("telegram", "telegram"),
            ("sound", "sound"),
        ] {
            let legacy = &raw["notification"][old]["enabled"];
            if let Some(value) = legacy
                .as_bool()
                .or_else(|| legacy.as_str().and_then(bool_text))
            {
                set_nested(
                    &mut config,
                    &["sources", "claude", "channels", new],
                    json!(value),
                );
            }
        }
        if let Some(url) = string(&raw["notification"]["feishu"]["webhook_url"]) {
            if value_urls(&config["channels"]["webhook"]["urls"]).is_empty() {
                set_nested(&mut config, &["channels", "webhook", "urls"], json!([url]));
            }
        }
    }
    config
}

fn set_nested(value: &mut Value, path: &[&str], new: Value) {
    let Some((last, parents)) = path.split_last() else {
        return;
    };
    let mut parent = value;
    for key in parents {
        let Some(object) = parent.as_object_mut() else {
            return;
        };
        parent = object.entry(*key).or_insert_with(|| json!({}));
    }
    if let Some(object) = parent.as_object_mut() {
        object.insert((*last).into(), new);
    }
}
fn merge(base: &mut Value, overrides: &Value) {
    if let (Some(target), Some(source)) = (base.as_object_mut(), overrides.as_object()) {
        for (key, value) in source {
            merge(target.entry(key).or_insert(Value::Null), value);
        }
    } else {
        base.clone_from(overrides);
    }
}

fn preserve_extensions(previous: &Value, patch: &mut Value, defaults: &Value) {
    if let (Some(prior), Some(target)) = (previous.as_object(), patch.as_object_mut()) {
        for (key, value) in prior {
            match target.get_mut(key) {
                Some(incoming) => preserve_extensions(value, incoming, &defaults[key]),
                None if defaults.get(key).is_none() => {
                    target.insert(key.clone(), value.clone());
                }
                None if value.is_object() => {
                    let mut extensions = json!({});
                    preserve_extensions(value, &mut extensions, &defaults[key]);
                    if extensions.as_object().is_some_and(|map| !map.is_empty()) {
                        target.insert(key.clone(), extensions);
                    }
                }
                None => (),
            }
        }
    }
}
pub fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(n) => n.as_f64().is_some_and(|n| n != 0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}
pub fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str()?.trim().parse::<f64>().ok())
        .filter(|f| f.is_finite())
}
pub fn string(value: &Value) -> Option<&str> {
    value.as_str().map(str::trim).filter(|s| !s.is_empty())
}
pub fn bool_text(text: &str) -> Option<bool> {
    if text.trim().eq_ignore_ascii_case("true") {
        Some(true)
    } else if text.trim().eq_ignore_ascii_case("false") {
        Some(false)
    } else {
        None
    }
}
