use super::{
    network::{self, Failure, Reply},
    Destination, Outcome, Rendered, Stage,
};
use notify_config::{bool_text, number, string, truthy, Environment, Settings};
use notify_types::Notification;
use regex::{Captures, Regex};
use serde_json::{json, Value};
use std::{
    fs::File,
    io::Read,
    sync::OnceLock,
    time::{Duration, Instant},
};
use url::Url;

const MARKER: &str = "AI提醒";
const TRUNCATION: &str = "\n\n...(内容过长已截断)";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Provider {
    Feishu,
    DingTalk,
    WeCom,
    Generic,
}

impl Provider {
    fn detect(url: &Url) -> Self {
        let host = url.host_str().unwrap_or_default().trim_end_matches('.');
        let domain = |name| {
            host == name
                || host
                    .strip_suffix(name)
                    .is_some_and(|prefix| prefix.ends_with('.'))
        };
        if domain("qyapi.weixin.qq.com") {
            Self::WeCom
        } else if domain("oapi.dingtalk.com") {
            Self::DingTalk
        } else if domain("feishu.cn") || domain("larksuite.com") {
            Self::Feishu
        } else {
            Self::Generic
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Feishu => "feishu",
            Self::DingTalk => "dingtalk",
            Self::WeCom => "wecom",
            Self::Generic => "generic",
        }
    }
}

struct Options {
    card: bool,
    include_output: bool,
    max_length: usize,
    ding_text: bool,
    template: Option<Value>,
}
impl Options {
    fn new(cfg: &Settings, env: &Environment) -> Self {
        let channel = &cfg.value()["channels"]["webhook"];
        let env_card = env
            .nonempty(cfg.env_name("webhook", "useFeishuCardEnv", "WEBHOOK_USE_FEISHU_CARD"))
            .or_else(|| env.nonempty("WEBHOOK_FORMAT"));
        let card = env_card
            .and_then(|value| match value.to_ascii_lowercase().as_str() {
                "card" | "interactive" => Some(true),
                "post" => Some(false),
                _ => bool_text(value),
            })
            .unwrap_or_else(|| truthy(&channel["useFeishuCard"]));
        let include_output = env
            .nonempty(cfg.env_name(
                "webhook",
                "includeOutputWhenSummaryEnv",
                "WEBHOOK_INCLUDE_OUTPUT_WHEN_SUMMARY",
            ))
            .and_then(bool_text)
            .unwrap_or_else(|| truthy(&channel["includeOutputWhenSummary"]));
        let max_length = env
            .nonempty(cfg.env_name("webhook", "outputMaxLengthEnv", "WEBHOOK_OUTPUT_MAX_LENGTH"))
            .and_then(|n| n.parse::<f64>().ok())
            .or_else(|| number(&channel["outputMaxLength"]))
            .filter(|n| n.is_finite() && *n > 0.0)
            .unwrap_or(3000.0)
            .clamp(1.0, 64_000.0) as usize;
        let template = if card {
            string(&channel["cardTemplatePath"]).and_then(load_template)
        } else {
            None
        };
        Self {
            card,
            include_output,
            max_length,
            ding_text: channel["dingTalkFormat"] == "text",
            template,
        }
    }
}

fn load_template(path: &str) -> Option<Value> {
    let file = File::open(path).ok()?;
    let mut data = Vec::new();
    file.take(256 * 1024 + 1).read_to_end(&mut data).ok()?;
    if data.len() > 256 * 1024 {
        return None;
    }
    let card: Value =
        serde_json::from_slice(data.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&data)).ok()?;
    (card["body"]["elements"].is_array() || card["elements"].is_array()).then_some(card)
}

pub(super) fn send(
    cfg: &Settings,
    env: &Environment,
    note: &Notification,
    text: &Rendered,
) -> Outcome {
    let urls = cfg.webhook_urls(env, &note.source);
    if urls.is_empty() {
        return Outcome::failed("webhook", Stage::NotSent, "未配置WEBHOOK_URLS");
    }
    let options = Options::new(cfg, env);
    let window = number(&cfg.value()["channels"]["webhook"]["deliveryTimeoutMs"])
        .unwrap_or(45_000.0)
        .clamp(100.0, 120_000.0) as u64;
    let deadline = Instant::now() + Duration::from_millis(window);
    let request_timeout = network::timeout(cfg, "webhook");
    let destinations: Vec<_> = urls
        .iter()
        .enumerate()
        .map(|(index, raw)| {
            let mut dest = Destination {
                index,
                provider: "generic",
                format: "feishu_post",
                ok: false,
                stage: Stage::NotSent,
                attempts: 0,
                status: None,
                error: None,
            };
            match network::endpoint(raw) {
                Ok(url) => {
                    let provider = Provider::detect(&url);
                    let (format, payload) = render(provider, &options, cfg, env, note, text);
                    dest.provider = provider.name();
                    dest.format = format;
                    let request_id: String = note
                        .event_id
                        .chars()
                        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-')
                        .take(80)
                        .collect();
                    let idempotency = format!("{request_id}-{index}");
                    send_target(
                        &url,
                        provider,
                        &payload,
                        request_timeout,
                        deadline,
                        &idempotency,
                        &mut dest,
                    );
                }
                Err(error) => dest.error = Some(error.message),
            }
            dest
        })
        .collect();
    let ok = destinations.iter().all(|result| result.ok);
    let stage = if ok {
        if destinations.iter().all(|d| d.stage == Stage::Confirmed) {
            Stage::Confirmed
        } else {
            Stage::Sent
        }
    } else if destinations.iter().any(|d| d.stage == Stage::Unknown) {
        Stage::Unknown
    } else if destinations.iter().any(|d| d.stage == Stage::Rejected) {
        Stage::Rejected
    } else {
        Stage::NotSent
    };
    let error = (!ok).then(|| {
        destinations
            .iter()
            .filter_map(|d| d.error.as_ref().map(|e| format!("{}: {e}", d.provider)))
            .collect::<Vec<_>>()
            .join(" / ")
    });
    Outcome {
        channel: "webhook",
        ok,
        error,
        stage,
        message_id: None,
        destinations,
    }
}

fn send_target(
    url: &Url,
    provider: Provider,
    body: &Value,
    timeout: Duration,
    deadline: Instant,
    idempotency: &str,
    out: &mut Destination,
) {
    while out.attempts < 3 {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            if out.attempts == 0 {
                out.error = Some("delivery_deadline".into());
            }
            break;
        }
        out.attempts += 1;
        let reply = network::agent(timeout.min(remaining), None).and_then(|agent| {
            network::post(&agent, url, body, &[("Idempotency-Key", idempotency)])
        });
        let reply = match reply {
            Ok(reply) => reply,
            Err(error) => {
                out.stage = error.stage;
                out.error = Some(error.message);
                return;
            }
        };
        out.status = Some(reply.status);
        match evaluate(provider, &reply) {
            Ok(stage) => {
                out.ok = true;
                out.stage = stage;
                out.error = None;
                return;
            }
            Err(error) => {
                out.stage = error.stage;
                out.error = Some(error.message);
            }
        }
        if !(reply.status == 429 || (500..600).contains(&reply.status)) || out.attempts == 3 {
            break;
        }
        let delay = reply
            .retry_after
            .unwrap_or(Duration::from_millis(500 * out.attempts as u64));
        if delay >= deadline.saturating_duration_since(Instant::now()) {
            break;
        }
        std::thread::sleep(delay);
    }
}

fn evaluate(provider: Provider, reply: &Reply) -> Result<Stage, Failure> {
    if !network::success(reply.status) {
        return Err(Failure::new(
            Stage::Rejected,
            format!("HTTP {}", reply.status),
        ));
    }
    let body = serde_json::from_slice::<Value>(&reply.body).unwrap_or(Value::Null);
    let code_fields = match provider {
        Provider::DingTalk | Provider::WeCom => &["errcode"][..],
        Provider::Feishu => &["code", "StatusCode", "status_code"],
        Provider::Generic => &["errcode", "code", "StatusCode"],
    };
    if let Some(code) = code_fields.iter().find_map(|key| {
        body[key]
            .as_i64()
            .or_else(|| body[key].as_str()?.parse().ok())
    }) {
        return if code == 0 {
            Ok(Stage::Confirmed)
        } else {
            Err(Failure::new(
                Stage::Rejected,
                format!("provider error {code}"),
            ))
        };
    }
    if body["ok"] == false
        || body["success"] == false
        || body.get("error").is_some_and(|value| match value {
            Value::Null | Value::Bool(false) => false,
            Value::String(text) => !text.trim().is_empty(),
            _ => true,
        })
    {
        return Err(Failure::new(
            Stage::Rejected,
            "provider rejected the message",
        ));
    }
    if provider == Provider::Generic {
        return Ok(if body["ok"] == true || body["success"] == true {
            Stage::Confirmed
        } else {
            Stage::Sent
        });
    }
    Err(Failure::new(
        Stage::Unknown,
        "business confirmation missing",
    ))
}

fn render(
    provider: Provider,
    opts: &Options,
    cfg: &Settings,
    env: &Environment,
    note: &Notification,
    text: &Rendered,
) -> (&'static str, Value) {
    let output = if !text.has_summary || opts.include_output {
        note.task.output.trim()
    } else {
        ""
    };
    if provider == Provider::Feishu && opts.card {
        return (
            "feishu_card",
            json!({"msg_type":"interactive","card":feishu_card(opts,cfg,env,text,output)}),
        );
    }
    let output = limited(output, opts.max_length);
    let mut blocks = vec![text.meta.clone()];
    if text.has_summary {
        blocks.push(format!("**AI 摘要**\n{}", text.task));
    }
    if let Some(failure) = &text.summary_failure {
        blocks.push(format!("**AI 摘要**：{failure}"));
    }
    if !output.is_empty() {
        if text.has_summary || text.summary_failure.is_some() {
            blocks.push("---".into());
            blocks.push(format!("原文\n{output}"));
        } else {
            blocks.push(format!("输出内容：\n{output}"));
        }
    }
    if matches!(provider, Provider::DingTalk | Provider::WeCom) {
        blocks.insert(0, text.title.clone());
    }
    let mut message = blocks.join("\n\n");
    if !message.contains(MARKER) && !text.title.contains(MARKER) {
        message = format!("{MARKER}\n\n{message}");
    }
    match provider {
        Provider::DingTalk if !opts.ding_text => (
            "dingtalk_markdown",
            json!({"msgtype":"markdown","markdown":{"title":text.title,"text":message}}),
        ),
        Provider::DingTalk => (
            "dingtalk_text",
            json!({"msgtype":"text","text":{"content":message}}),
        ),
        Provider::WeCom => (
            "wecom_text",
            json!({"msgtype":"text","text":{"content":message}}),
        ),
        _ => (
            "feishu_post",
            json!({"msg_type":"post","content":{"post":{"zh_cn":{"title":text.title,"content":[[{"tag":"text","text":message}]]}}}}),
        ),
    }
}

fn limited(output: &str, limit: usize) -> String {
    if output.encode_utf16().count() <= limit {
        output.to_owned()
    } else {
        let mut used = 0;
        let kept: String = output
            .chars()
            .take_while(|ch| {
                used += ch.len_utf16();
                used <= limit
            })
            .collect();
        format!("{kept}{TRUNCATION}")
    }
}

fn feishu_card(
    opts: &Options,
    cfg: &Settings,
    env: &Environment,
    text: &Rendered,
    output: &str,
) -> Value {
    static CARD: OnceLock<Value> = OnceLock::new();
    static LOGOS: OnceLock<Value> = OnceLock::new();
    static IMAGES: OnceLock<Regex> = OnceLock::new();
    static KEY: OnceLock<Regex> = OnceLock::new();
    static MARKER_PREFIX: OnceLock<Regex> = OnceLock::new();
    let card = CARD.get_or_init(|| {
        serde_json::from_str(include_str!("../assets/feishu-card.json"))
            .expect("built-in Feishu card")
    });
    let logos = LOGOS.get_or_init(|| {
        serde_json::from_str(include_str!("../assets/feishu-logos.json"))
            .expect("built-in Feishu logos")
    });
    let key = KEY.get_or_init(|| Regex::new(r"^img_[A-Za-z0-9_-]+$").unwrap());
    let output = IMAGES
        .get_or_init(|| Regex::new(r"!\[([^\]]*)\]\(([^)]+)\)").unwrap())
        .replace_all(output, |matched: &Captures<'_>| {
            if key.is_match(&matched[2]) {
                return matched[0].to_owned();
            }
            let label = if matched[1].is_empty() {
                "请在原会话查看"
            } else {
                &matched[1]
            };
            format!("[图片：{label}]")
        });
    let source = text.source.to_ascii_lowercase();
    let custom_logo = match source.as_str() {
        "antigravity" => "FEISHU_ANTIGRAVITY_LOGO_KEY",
        "grok cli" => "FEISHU_GROK_LOGO_KEY",
        _ => "",
    };
    let theme = super::platform::card_theme(cfg, env);
    let logo = env
        .nonempty(custom_logo)
        .filter(|logo| key.is_match(logo))
        .or_else(|| logos[&source][theme].as_str())
        .or_else(|| logos[&source]["light"].as_str())
        .or_else(|| logos["claude"]["light"].as_str())
        .unwrap_or("");
    let mut card = opts.template.clone().unwrap_or_else(|| card.clone());
    let task = MARKER_PREFIX
        .get_or_init(|| Regex::new(r"^AI提醒(?:\s+|$)").unwrap())
        .replace(text.task.trim(), "");
    let completion_label =
        !custom_logo.is_empty() && !text.has_summary && task == format!("{} 完成", text.source);
    let template_task = card.to_string().contains("{TASK_INFO}");
    let inject_task = !task.is_empty() && !template_task && !completion_label;
    let output = escape_angles(&limited(&output, 3000));
    let vars = [
        (
            "FOLDER_NAME",
            if text.project.is_empty() {
                "未知项目"
            } else {
                &text.project
            },
        ),
        ("COMPLETE_TIME", &text.timestamp),
        ("SPENT_TIME", text.duration.as_deref().unwrap_or("未知")),
        ("CLI_NAME", &text.source),
        ("logo", logo),
        ("TASK_INFO", &task),
        ("OUTPUT_CONTENT", &output),
    ];
    substitute(&mut card, &vars);
    let marker_present = card.to_string().contains(MARKER);
    let elements = if card["body"]["elements"].is_array() {
        card["body"]["elements"].as_array_mut()
    } else {
        card["elements"].as_array_mut()
    };
    if let Some(elements) = elements {
        if inject_task && (output.is_empty() || text.has_summary) {
            let label = if text.has_summary {
                "AI提醒 AI摘要"
            } else if custom_logo.is_empty() {
                "AI提醒 原文"
            } else {
                "AI提醒"
            };
            elements.push(markdown(format!("**{label}**\n\n{}", escape_angles(&task))));
        }
        if let Some(failure) = &text.summary_failure {
            elements.push(markdown(format!(
                "**AI提醒 AI摘要**：{}",
                escape_angles(failure)
            )));
        }
        if !output.is_empty() {
            elements.push(json!({"tag":"hr","margin":"12px 0 12px 0"}));
            let label = if text.has_summary || text.summary_failure.is_some() {
                "原文"
            } else {
                "AI提醒 原文"
            };
            elements.push(markdown(format!("**{label}**\n\n{output}")));
        }
        if !marker_present
            && !elements.iter().any(|el| {
                el["content"]
                    .as_str()
                    .is_some_and(|text| text.contains(MARKER))
            })
        {
            let hint = if source == "antigravity" && completion_label && output.is_empty() {
                "\n\n未能读取本轮回复正文，请在 Antigravity 中查看。"
            } else {
                ""
            };
            elements.push(markdown(format!("**{MARKER}**{hint}")));
        }
    }
    card
}

fn markdown(content: String) -> Value {
    json!({"tag":"markdown","content":content,"text_align":"left","text_size":"normal_v2","margin":"8px 0 0 0"})
}

fn escape_angles(text: &str) -> String {
    text.replace('<', "&lt;").replace('>', "&gt;")
}

fn substitute(value: &mut Value, vars: &[(&str, &str)]) {
    static PLACEHOLDERS: OnceLock<Regex> = OnceLock::new();
    match value {
        Value::String(text) => {
            let pattern = PLACEHOLDERS.get_or_init(|| Regex::new(r"\$?\{(FOLDER_NAME|COMPLETE_TIME|SPENT_TIME|CLI_NAME|logo|TASK_INFO|OUTPUT_CONTENT)\}").unwrap());
            *text = pattern
                .replace_all(text, |capture: &Captures<'_>| {
                    vars.iter()
                        .find(|(key, _)| *key == &capture[1])
                        .map_or("", |(_, val)| *val)
                        .to_owned()
                })
                .into_owned();
        }
        Value::Array(list) => list.iter_mut().for_each(|value| substitute(value, vars)),
        Value::Object(map) => map.values_mut().for_each(|value| substitute(value, vars)),
        _ => (),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify_config::Paths;
    use notify_types::{NotificationKind, Origin, Task};

    fn note() -> Notification {
        Notification {
            event_id: "webhook-fixture".into(), source: "codex".into(), session_id: "sample".into(),
            turn_id: None, cwd: None, origin: Origin::Hook, timestamp: 1_700_000_000_000,
            kind: NotificationKind::Complete, task: Task {
                title: "Codex 完成".into(), output: "![local](C:/private.png) ![cloud](https://example.invalid/image) ![uploaded](img_abc)".into(),
                duration_ms: Some(14_000), ..Task::default()
            }
        }
    }

    #[test]
    fn provider_routing_uses_host_boundaries_and_requires_business_confirmation() {
        for (domain, provider, reply) in [
            ("open.feishu.cn", Provider::Feishu, r#"{"code":0}"#),
            (
                "open.larksuite.com",
                Provider::Feishu,
                r#"{"StatusCode":0}"#,
            ),
            ("oapi.dingtalk.com", Provider::DingTalk, r#"{"errcode":0}"#),
            ("qyapi.weixin.qq.com", Provider::WeCom, r#"{"errcode":0}"#),
            (
                "open.feishu.cn.other.invalid",
                Provider::Generic,
                r#"{"ok":true}"#,
            ),
        ] {
            let url = Url::parse(&format!("https://{domain}/private/path")).unwrap();
            assert!(Provider::detect(&url) == provider);
            let reply = Reply {
                status: 200,
                body: reply.as_bytes().to_owned(),
                retry_after: None,
            };
            assert!(matches!(evaluate(provider, &reply), Ok(Stage::Confirmed)));
            let rejected = Reply { status:200, body:br#"{"errcode":400,"code":"400","errmsg":"https://secret.invalid/?token=abcdef"}"#.to_vec(), retry_after:None };
            let Err(error) = evaluate(provider, &rejected) else {
                panic!("business rejection")
            };
            assert_eq!(error.stage, Stage::Rejected);
            assert!(!error.message.contains("secret"));
            let missing = Reply {
                status: 200,
                body: b"{}".to_vec(),
                retry_after: None,
            };
            if provider == Provider::Generic {
                assert!(matches!(evaluate(provider, &missing), Ok(Stage::Sent)));
            } else {
                assert!(
                    matches!(evaluate(provider, &missing), Err(error) if error.stage == Stage::Unknown)
                );
            }
        }
    }

    #[test]
    fn feishu_custom_template_replaces_variables_retains_uploaded_images_and_handles_summary() {
        let temp = tempfile::tempdir().unwrap();
        let paths = Paths::resolve(
            temp.path().to_owned(),
            temp.path().join("ai-reminder"),
            temp.path().to_owned(),
            &Environment::default(),
            false,
        );
        let settings = Settings::load(&paths, &Environment::default());
        let env = Environment::new([("FEISHU_CARD_THEME".into(), "dark".into())]);
        let opts = Options {
            card: true,
            include_output: true,
            max_length: 3000,
            ding_text: false,
            template: Some(
                json!({"schema":"2.0","header":{"title":{"content":"{CLI_NAME} ${TASK_INFO}"},"icon":{"img_key":"{logo}"}},
                "body":{"elements":[{"tag":"markdown","content":"{FOLDER_NAME} {SPENT_TIME}" }] }}),
            ),
        };
        let note = note();
        let summary = notify_summary::SummaryResult {
            text: Some("A useful result".into()),
            error: None,
            status: Some(200),
        };
        let rendered = Rendered::new(&note, Some(&summary));
        let (format, payload) = render(Provider::Feishu, &opts, &settings, &env, &note, &rendered);
        assert_eq!(format, "feishu_card");
        assert_eq!(
            payload["card"]["header"]["title"]["content"],
            "Codex A useful result"
        );
        let raw = payload.to_string();
        assert!(raw.contains("未知项目"));
        assert!(raw.contains("img_v3_02u8_789a1ca1"));
        assert!(raw.contains("[图片：local]") && raw.contains("[图片：cloud]"));
        assert!(raw.contains("![uploaded](img_abc)"));
        assert!(!raw.contains("C:/private.png"));
        let opts = Options {
            include_output: false,
            ..opts
        };
        let (_, without_output) =
            render(Provider::Feishu, &opts, &settings, &env, &note, &rendered);
        assert!(!without_output.to_string().contains("img_abc"));
    }

    #[test]
    fn dingtalk_markdown_wecom_text_and_generic_post_share_legacy_marker() {
        let temp = tempfile::tempdir().unwrap();
        let env = Environment::default();
        let paths = Paths::resolve(
            temp.path().to_owned(),
            temp.path().join("ai-reminder"),
            temp.path().to_owned(),
            &env,
            false,
        );
        let settings = Settings::load(&paths, &env);
        let opts = Options {
            card: false,
            include_output: false,
            max_length: 8,
            ding_text: false,
            template: None,
        };
        let note = note();
        let text = Rendered::new(&note, None);
        for (provider, format) in [
            (Provider::DingTalk, "dingtalk_markdown"),
            (Provider::WeCom, "wecom_text"),
            (Provider::Generic, "feishu_post"),
        ] {
            let (actual, payload) = render(provider, &opts, &settings, &env, &note, &text);
            assert_eq!(actual, format);
            let raw = payload.to_string();
            assert_eq!(raw.matches(MARKER).count(), 1);
            assert!(raw.contains("内容过长已截断"));
        }
        assert_eq!(
            render(
                Provider::DingTalk,
                &Options {
                    ding_text: true,
                    ..opts
                },
                &settings,
                &env,
                &note,
                &text
            )
            .0,
            "dingtalk_text"
        );
    }
}
