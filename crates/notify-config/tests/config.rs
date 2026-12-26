use notify_config::{Environment, Paths, Settings};
use serde_json::{json, Value};
use std::path::Path;

fn paths(root: &Path, env: &Environment, mac: bool) -> Paths {
    Paths::resolve(
        root.join("cwd"),
        root.join("bin/ai-reminder"),
        root.join("home"),
        env,
        mac,
    )
}
fn env(vars: &[(&str, &str)]) -> Environment {
    Environment::new(
        vars.iter()
            .map(|(key, value)| (key.to_string(), value.to_string())),
    )
}
fn file(path: &Path, data: impl AsRef<[u8]>) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, data).unwrap();
}

#[test]
fn environment_priority_is_explicit_or_inherited_and_first_file_only() {
    let sandbox = tempfile::tempdir().unwrap();
    let explicit = sandbox.path().join("profile.env");
    file(&explicit,"WEBHOOK_URLS=https://explicit.invalid\nSOUND_ENABLED=false\nONLY_EXPLICIT=\"line\\nnext\"\n");
    let explicit_value = explicit.to_str().unwrap();
    let process = env(&[
        ("AI_CLI_COMPLETE_NOTIFY_ENV_PATH", explicit_value),
        ("WEBHOOK_URLS", "https://process.invalid"),
    ]);
    let picked = paths(sandbox.path(), &process, false);
    file(&picked.cwd.join(".env"), "ONLY_CWD=1\n");
    file(
        &picked.exe.with_file_name(".env"),
        "WEBHOOK_URLS=https://beside.invalid\nCODEX_WEBHOOK_URLS=https://source.invalid\n",
    );
    let loaded = process.load(&picked.candidates, picked.explicit_env.as_deref());
    assert_eq!(
        loaded.nonempty("WEBHOOK_URLS"),
        Some("https://explicit.invalid")
    );
    assert_eq!(loaded.get("ONLY_EXPLICIT"), Some("line\nnext"));
    assert_eq!(loaded.get("ONLY_CWD"), None);
    assert_eq!(loaded.describe("WEBHOOK_URLS", false).source, "env-file");

    let process = env(&[("WEBHOOK_URLS", "https://process.invalid")]);
    let picked = paths(sandbox.path(), &process, false);
    let loaded = process.load(&picked.candidates, None);
    assert_eq!(
        loaded.nonempty("WEBHOOK_URLS"),
        Some("https://process.invalid")
    );
    assert_eq!(
        loaded.describe("WEBHOOK_URLS", false).shadows_env_file,
        Some(true)
    );
    assert_eq!(loaded.get("ONLY_CWD"), None);
    let cfg = Settings::load(&picked, &loaded);
    assert_eq!(
        cfg.webhook_urls(&loaded, "codex"),
        ["https://source.invalid"]
    );
    assert_eq!(
        cfg.webhook_urls(&loaded, "claude"),
        ["https://process.invalid"]
    );
}

#[test]
fn packaged_macos_uses_data_dir_first_and_env_example_is_idempotent() {
    let sandbox = tempfile::tempdir().unwrap();
    let process = env(&[("AI_CLI_COMPLETE_NOTIFY_PACKAGED", "1")]);
    let picked = paths(sandbox.path(), &process, true);
    assert_eq!(picked.recommended_env, picked.data_dir.join(".env"));
    assert!(picked.env_status(true).example_created);
    assert!(!picked.env_status(true).example_created);
    file(&picked.data_dir.join(".env"), "NOTIFICATION_ENABLED=true\n");
    file(
        &picked.exe.with_file_name(".env"),
        "NOTIFICATION_ENABLED=false\n",
    );
    let loaded = process.load(&picked.candidates, None);
    assert_eq!(loaded.get("NOTIFICATION_ENABLED"), Some("true"));
}

#[test]
fn stored_flags_and_source_routing_precede_global_values() {
    let sandbox = tempfile::tempdir().unwrap();
    let process = env(&[
        ("NOTIFICATION_ENABLED", "false"),
        ("WEBHOOK_URLS", "https://global.invalid"),
        ("NOTIFICATION_DEDUPE_MS", "12"),
    ]);
    let picked = paths(sandbox.path(), &process, false);
    file(&picked.settings(),serde_json::to_vec(&json!({"version":2,
        "channels":{"webhook":{"enabled":true}},
        "sources":{"codex":{"minDurationMinutes":"1.5","webhookUrls":["https://config.invalid","https://config.invalid"]}}
    })).unwrap());
    let settings = Settings::load(&picked, &process);
    assert!(settings.channel_enabled("codex", "webhook"));
    assert_eq!(settings.threshold_ms("codex"), 90_000);
    assert_eq!(
        settings.webhook_urls(&process, "codex"),
        ["https://config.invalid"]
    );
    assert_eq!(settings.dedupe_ms(&process), 30_000);
}

#[test]
fn migration_saves_a_byte_backup_preserves_extensions_and_decodes_utf16() {
    let sandbox = tempfile::tempdir().unwrap();
    let process = Environment::default();
    let picked = paths(sandbox.path(), &process, false);
    let input = json!({"notification":{"feishu":{"enabled":"false","webhook_url":"https://legacy.invalid"}},
        "app":{"name":"迁移"},"extra":{"preserve":true}}).to_string();
    let bytes: Vec<_> = std::iter::once(0xfe)
        .chain(std::iter::once(0xff))
        .chain(input.encode_utf16().flat_map(u16::to_be_bytes))
        .collect();
    file(&picked.settings(), &bytes);
    let loaded = Settings::load(&picked, &process);
    assert_eq!(loaded.value()["app"]["name"], "迁移");
    assert_eq!(loaded.value()["extra"]["preserve"], true);
    assert!(!loaded.channel_enabled("claude", "webhook"));
    assert_eq!(
        loaded.webhook_urls(&process, "claude"),
        ["https://legacy.invalid"]
    );
    let changed = Settings::save_patch(&picked, &process, None).unwrap();
    assert_eq!(changed.value()["version"], 2);
    assert_eq!(
        std::fs::read(picked.settings().with_file_name("settings.json.bak")).unwrap(),
        bytes
    );

    file(
        &picked.settings(),
        serde_json::to_vec(
            &json!({"version":2,"ui":{"hideDockIcon":true,"extension":{"hash":7}},
        "channels":{"webhook":{"x-test":1,"enabled":false}}}),
        )
        .unwrap(),
    );
    let changed=Settings::save_patch(&picked,&process,Some(json!({"ui":{"language":"en"},"channels":{"webhook":{"urls":["https://patched.invalid"]}}}))).unwrap();
    assert_eq!(changed.value()["ui"]["hideDockIcon"], false);
    assert_eq!(changed.value()["ui"]["extension"]["hash"], 7);
    assert_eq!(changed.value()["channels"]["webhook"]["x-test"], 1);
    let valid: Value = serde_json::from_slice(&std::fs::read(picked.settings()).unwrap()).unwrap();
    assert_eq!(valid["ui"]["language"], "en");

    file(&picked.settings(), b"damaged");
    assert!(Settings::load(&picked, &process).warning.is_some());
    assert!(Settings::save_patch(&picked, &process, Some(json!({"version":2}))).is_err());
    assert_eq!(std::fs::read(picked.settings()).unwrap(), b"damaged");
}

#[test]
fn typed_views_preserve_legacy_coercion_and_defaults() {
    let sandbox = tempfile::tempdir().unwrap();
    let process = Environment::default();
    let picked = paths(sandbox.path(), &process, false);
    assert!(Settings::load(&picked, &process).ui().confirm_alert_enabled);
    file(
        &picked.settings(),
        serde_json::to_vec(&json!({
            "version": 2,
            "ui": {
                "language": "EN-us",
                "theme": " dark ",
                "notificationMode": "watch",
                "confirmAlert": {"enabled": true},
                "watchLogRetentionDays": 0,
                "autoFocusOnNotify": true,
                "focusTarget": "vscode",
                "forceMaximizeOnFocus": true
            },
            "daemon": {"mode": "managed", "standaloneFallback": false, "watchSources": "claude,codex"},
            "summary": {"deliveryBudgetMs": "5000"}
        }))
        .unwrap(),
    );
    let settings = Settings::load(&picked, &process);
    let ui = settings.ui();
    assert!(ui.english());
    assert_eq!(ui.theme.as_deref(), Some(" dark "));
    assert_eq!(ui.theme_card(), Some("dark"));
    assert!(ui.watch_only);
    assert!(ui.confirm_alert_enabled);
    assert_eq!(ui.watch_log_retention_days, 1);
    assert!(ui.auto_focus_on_notify);
    assert_eq!(ui.focus_target.as_deref(), Some("vscode"));
    assert!(ui.force_maximize_on_focus);
    let daemon = settings.daemon();
    assert_eq!(daemon.mode.as_deref(), Some("managed"));
    assert!(!daemon.standalone_fallback);
    assert_eq!(daemon.watch_sources.as_deref(), Some("claude,codex"));
    assert_eq!(settings.summary_delivery_budget_ms(), 5000);
    assert!(settings.watch_only());

    file(
        &picked.settings(),
        serde_json::to_vec(&json!({
            "version": 2,
            "ui": {"notificationMode": "hooks", "confirmAlert": {"enabled": "true"}},
            "daemon": {"standaloneFallback": "false"}
        }))
        .unwrap(),
    );
    let settings = Settings::load(&picked, &process);
    assert!(!settings.watch_only());
    assert!(!settings.ui().confirm_alert_enabled);
    assert!(settings.daemon().standalone_fallback);
    assert_eq!(settings.ui().watch_log_retention_days, 7);
    assert_eq!(settings.summary_delivery_budget_ms(), 0);
    assert_eq!(settings.ui().theme, None);
}

#[test]
fn typed_channel_views_preserve_coercion_and_defaults() {
    let sandbox = tempfile::tempdir().unwrap();
    let process = Environment::default();
    let picked = paths(sandbox.path(), &process, false);
    file(
        &picked.settings(),
        serde_json::to_vec(&json!({
            "version": 2,
            "channels": {
                "webhook": {
                    "useFeishuCard": "false",
                    "includeOutputWhenSummary": 1,
                    "outputMaxLength": "4000",
                    "cardTemplatePath": " card.json ",
                    "dingTalkFormat": "text",
                    "deliveryTimeoutMs": "1000",
                    "timeoutMs": 2500
                },
                "telegram": {
                    "botToken": " token ",
                    "proxyEnvCandidates": ["PROXY_A", 7, "PROXY_B"],
                    "apiUrl": "https://telegram.invalid",
                    "timeoutMs": "3000"
                },
                "email": {
                    "port": "2525",
                    "secure": "true",
                    "startTls": "required",
                    "host": " smtp.invalid "
                },
                "gotify": {
                    "url": " https://gotify.invalid ",
                    "priority": {"complete": "9", "error": 12}
                },
                "desktop": {"balloonMs": "4500", "appUserModelId": " App.Id "},
                "sound": {"volume": "50", "fallbackBeep": 0, "useCustom": "yes", "tts": 0}
            },
            "summary": {
                "enabled": 0,
                "provider": " openai ",
                "model": "model-x",
                "apiKey": "key",
                "timeoutMs": "4500",
                "maxTokens": 300,
                "prompt": " prompt ",
                "deliveryBudgetMs": "2500"
            }
        }))
        .unwrap(),
    );
    let settings = Settings::load(&picked, &process);
    let webhook = settings.webhook();
    assert!(webhook.use_feishu_card);
    assert_eq!(webhook.use_feishu_card_env, "WEBHOOK_USE_FEISHU_CARD");
    assert!(webhook.include_output_when_summary);
    assert_eq!(webhook.output_max_length, Some(4000.0));
    assert_eq!(webhook.card_template_path.as_deref(), Some("card.json"));
    assert!(webhook.ding_talk_text);
    assert_eq!(webhook.delivery_timeout_ms, Some(1000.0));
    assert_eq!(webhook.timeout_ms, Some(2500.0));

    let telegram = settings.telegram();
    assert_eq!(telegram.bot_token.as_deref(), Some("token"));
    assert_eq!(telegram.chat_id, None);
    assert_eq!(telegram.proxy_env_candidates, ["PROXY_A", "PROXY_B"]);
    assert_eq!(
        telegram.api_url.as_deref(),
        Some("https://telegram.invalid")
    );
    assert_eq!(telegram.timeout_ms, Some(3000.0));

    let email = settings.email();
    assert_eq!(email.host.as_deref(), Some("smtp.invalid"));
    assert_eq!(email.port, Some(2525));
    assert_eq!(email.secure, None);
    assert_eq!(email.start_tls.as_deref(), Some("required"));
    assert_eq!(email.timeout_ms, None);

    let gotify = settings.gotify();
    assert_eq!(gotify.url.as_deref(), Some("https://gotify.invalid"));
    assert_eq!(gotify.complete_priority, 5);
    assert_eq!(gotify.confirm_priority, 8);
    assert_eq!(gotify.error_priority, 12);

    let desktop = settings.desktop();
    assert_eq!(desktop.balloon_ms, Some(4500.0));
    assert_eq!(desktop.app_user_model_id.as_deref(), Some("App.Id"));

    let sound = settings.sound();
    assert_eq!(sound.volume, Some(50.0));
    assert!(!sound.fallback_beep);
    assert!(sound.use_custom);
    assert!(!sound.tts);

    let summary = settings.summary();
    assert!(!summary.enabled);
    assert_eq!(summary.provider.as_deref(), Some("openai"));
    assert_eq!(summary.model.as_deref(), Some("model-x"));
    assert_eq!(summary.api_key.as_deref(), Some("key"));
    assert_eq!(summary.timeout_ms, Some(4500.0));
    assert_eq!(summary.max_tokens, Some(300.0));
    assert_eq!(summary.prompt.as_deref(), Some("prompt"));
    assert_eq!(summary.delivery_budget_ms, 2500);
}
