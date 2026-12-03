use super::{Outcome, Rendered, Stage};
use notify_config::{bool_text, number, string, Environment, Settings};
use notify_types::{Notification, NotificationKind};
use regex::Regex;
use serde_json::{json, Value};
use std::{
    io::{self, Read},
    sync::OnceLock,
    time::Duration,
};
use url::Url;

pub(super) struct Failure {
    pub stage: Stage,
    pub message: String,
}

impl Failure {
    pub fn new(stage: Stage, message: impl Into<String>) -> Self {
        Self {
            stage,
            message: message.into(),
        }
    }
    fn config(message: impl Into<String>) -> Self {
        Self::new(Stage::NotSent, message)
    }
    fn http(status: u16) -> Self {
        Self::new(Stage::Rejected, format!("HTTP {status}"))
    }
}

pub(super) struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
    pub retry_after: Option<Duration>,
}

pub(super) fn endpoint(input: &str) -> Result<Url, Failure> {
    Url::parse(input)
        .ok()
        .filter(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.host_str().is_some()
                && url.username().is_empty()
                && url.password().is_none()
        })
        .ok_or_else(|| Failure::config("invalid HTTP endpoint"))
}

pub(super) fn agent(timeout: Duration, proxy: Option<&str>) -> Result<ureq::Agent, Failure> {
    let proxy = if let Some(proxy) = proxy {
        let scheme = Url::parse(proxy)
            .ok()
            .is_some_and(|url| matches!(url.scheme(), "http" | "https"));
        if !scheme {
            return Err(Failure::config("invalid HTTP(S) proxy"));
        }
        Some(ureq::Proxy::new(proxy).map_err(|_| Failure::config("invalid HTTP(S) proxy"))?)
    } else {
        None
    };
    Ok(ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .timeout_connect(Some((timeout / 2).min(Duration::from_secs(3))))
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .proxy(proxy)
        .build()
        .into())
}

pub(super) fn post(
    agent: &ureq::Agent,
    url: &Url,
    body: &Value,
    headers: &[(&str, &str)],
) -> Result<Reply, Failure> {
    let mut req = agent.post(url.as_str());
    for &(name, value) in headers {
        req = req.header(name, value);
    }
    let response = match req.send_json(body) {
        Ok(response) => response,
        Err(error) => {
            let timeout = matches!(&error, ureq::Error::Timeout(_))
                || matches!(&error,
                ureq::Error::Io(source) if matches!(source.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock));
            let stage = match &error {
                ureq::Error::HostNotFound
                | ureq::Error::ConnectionFailed
                | ureq::Error::ConnectProxyFailed(_)
                | ureq::Error::Timeout(ureq::Timeout::Connect | ureq::Timeout::Resolve) => {
                    Stage::NotSent
                }
                ureq::Error::Io(source)
                    if matches!(
                        source.kind(),
                        io::ErrorKind::ConnectionRefused
                            | io::ErrorKind::HostUnreachable
                            | io::ErrorKind::NetworkUnreachable
                    ) =>
                {
                    Stage::NotSent
                }
                _ => Stage::Unknown,
            };
            return Err(Failure::new(
                stage,
                if timeout { "timeout" } else { "network_error" },
            ));
        }
    };
    let status = response.status().as_u16();
    let retry_after = response
        .headers()
        .get("Retry-After")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .map(Duration::from_secs);
    let mut body = Vec::new();
    // Error statuses already identify the transport result and their bodies can contain secrets.
    if success(status) || status == 400 {
        match response
            .into_body()
            .into_reader()
            .take(1024 * 1024 + 1)
            .read_to_end(&mut body)
        {
            Ok(len) if len <= 1024 * 1024 => (),
            Ok(_) => return Err(Failure::new(Stage::Unknown, "response_too_large")),
            Err(error) => {
                let reason = if matches!(
                    error.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                ) {
                    "timeout"
                } else {
                    "response_read_failed"
                };
                return Err(Failure::new(Stage::Unknown, reason));
            }
        }
    }
    Ok(Reply {
        status,
        body,
        retry_after,
    })
}

pub(super) fn success(status: u16) -> bool {
    (200..300).contains(&status)
}

pub(super) fn timeout(cfg: &Settings, channel: &str) -> Duration {
    let ms = number(&cfg.value()["channels"][channel]["timeoutMs"])
        .unwrap_or(10_000.0)
        .clamp(100.0, 60_000.0) as u64;
    Duration::from_millis(ms)
}

pub(super) fn send(
    channel: &'static str,
    cfg: &Settings,
    env: &Environment,
    note: &Notification,
    text: &Rendered,
) -> Outcome {
    let result = match channel {
        "gotify" => gotify(cfg, env, note, text).map(|_| (Stage::Sent, None)),
        "telegram" => telegram_send(cfg, env, note, text).map(|id| (Stage::Confirmed, id)),
        "email" => email(cfg, env, note, text).map(|id| (Stage::Confirmed, Some(id))),
        _ => Err(Failure::config("unknown channel")),
    };
    match result {
        Ok((stage, id)) => {
            let mut outcome = Outcome::from(channel, stage, Ok(()));
            outcome.message_id = id;
            outcome
        }
        Err(error) => Outcome::failed(channel, error.stage, error.message),
    }
}

fn gotify(
    cfg: &Settings,
    env: &Environment,
    note: &Notification,
    text: &Rendered,
) -> Result<(), Failure> {
    let root = cfg.channel_value(env, "gotify", "url", "urlEnv", "GOTIFY_URL");
    let token = cfg.channel_value(env, "gotify", "appToken", "appTokenEnv", "GOTIFY_APP_TOKEN");
    if root.is_empty() || token.is_empty() {
        return Err(Failure::config("未配置 Gotify"));
    }
    let mut url = endpoint(&root)?
        .join("/message")
        .map_err(|_| Failure::config("Gotify URL 无效"))?;
    url.query_pairs_mut().append_pair("token", &token);
    let en = cfg.value()["ui"]["language"]
        .as_str()
        .is_some_and(|v| v.to_ascii_lowercase().starts_with("en"));
    let (key, default, suffix) = match note.kind {
        NotificationKind::Complete => ("complete", 5, ""),
        NotificationKind::Confirm => (
            "confirm",
            8,
            if en {
                " · Needs confirmation"
            } else {
                " · 待确认"
            },
        ),
        NotificationKind::Error => ("error", 10, if en { " · Failed" } else { " · 失败" }),
    };
    let priority = cfg.value()["channels"]["gotify"]["priority"][key]
        .as_i64()
        .unwrap_or(default);
    let base = if text.project.is_empty() {
        format!("[{}]", text.source)
    } else {
        format!("[{}] {}", text.source, text.project)
    };
    let title = truncate(
        &format!("{base}{suffix}")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
        80,
        "…",
    );
    let response = post(
        &agent(timeout(cfg, "gotify"), None)?,
        &url,
        &json!({"title": title,"message":format!("{}\n\n{}",text.task,text.meta),"priority":priority}),
        &[],
    )?;
    if success(response.status) {
        Ok(())
    } else {
        Err(Failure::http(response.status))
    }
}

struct Telegram {
    token: String,
    chat: String,
    proxy: Option<String>,
    root: String,
    timeout: Duration,
    diagnostics: Value,
}

fn telegram(cfg: &Settings, env: &Environment) -> Telegram {
    let token_name = cfg.env_name("telegram", "botTokenEnv", "TELEGRAM_BOT_TOKEN");
    let chat_name = cfg.env_name("telegram", "chatIdEnv", "TELEGRAM_CHAT_ID");
    let channel = &cfg.value()["channels"]["telegram"];
    let json_token = string(&channel["botToken"]);
    let json_chat = string(&channel["chatId"]);
    let token = env
        .nonempty(token_name)
        .or(json_token)
        .unwrap_or_default()
        .to_owned();
    let chat = env
        .nonempty(chat_name)
        .or(json_chat)
        .unwrap_or_default()
        .to_owned();
    let proxy = channel["proxyEnvCandidates"]
        .as_array()
        .and_then(|names| {
            names
                .iter()
                .filter_map(Value::as_str)
                .find_map(|name| env.nonempty(name))
        })
        .or_else(|| string(&channel["proxyUrl"]))
        .map(str::to_owned);
    let root = string(&channel["apiUrl"])
        .unwrap_or("https://api.telegram.org")
        .to_owned();
    let diagnostics = json!({
        "tokenSource":env.describe(token_name,json_token.is_some()), "chatIdSource":env.describe(chat_name,json_chat.is_some()),
        "settingsTokenOverridden":env.nonempty(token_name).zip(json_token).is_some_and(|(a,b)| a!=b),
        "proxyEnabled":proxy.is_some()
    });
    Telegram {
        token,
        chat,
        proxy,
        root,
        timeout: timeout(cfg, "telegram"),
        diagnostics,
    }
}

const TELEGRAM_UNAUTHORIZED: &str = "Telegram rejected the Bot Token currently used by this app (401 Unauthorized). /start and Chat ID do not fix authentication. Check the credential source; verify the token with getMe or regenerate it with @BotFather.";
const TELEGRAM_PARSE: &str = "Telegram rejected message formatting";

fn telegram_method(credentials: &Telegram, method: &str, body: Value) -> Result<Value, Failure> {
    if credentials.token.is_empty() {
        return Err(Failure::config("Telegram Bot Token is not configured."));
    }
    let valid = credentials.token.split_once(':').is_some_and(|(id, key)| {
        !id.is_empty()
            && !key.is_empty()
            && id.bytes().all(|b| b.is_ascii_digit())
            && key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    });
    if !valid {
        return Err(Failure::config("Telegram Bot Token format is invalid."));
    }
    let mut url = endpoint(&credentials.root)?;
    let local = match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain("localhost")) => true,
        _ => false,
    };
    if url.scheme() != "https" && !local {
        return Err(Failure::config("Telegram requires HTTPS"));
    }
    let path = format!(
        "{}/bot{}/{method}",
        url.path().trim_end_matches('/'),
        credentials.token
    );
    url.set_path(&path);
    url.set_query(None);
    let response = post(
        &agent(credentials.timeout, credentials.proxy.as_deref())?,
        &url,
        &body,
        &[],
    )?;
    let value: Value = serde_json::from_slice(&response.body).unwrap_or(Value::Null);
    let code = value["error_code"].as_i64();
    if response.status == 401 || code == Some(401) {
        return Err(Failure::new(Stage::Rejected, TELEGRAM_UNAUTHORIZED));
    }
    if success(response.status) && value["ok"] == true {
        return Ok(value["result"].clone());
    }
    if (response.status == 400 || code == Some(400))
        && value["description"].as_str().is_some_and(|text| {
            let lower = text.to_ascii_lowercase();
            lower.contains("can't parse entities") || lower.contains("unsupported start tag")
        })
    {
        return Err(Failure::new(Stage::Rejected, TELEGRAM_PARSE));
    }
    if !success(response.status) {
        return Err(Failure::http(response.status));
    }
    if value["ok"] == false {
        return Err(Failure::new(
            Stage::Rejected,
            code.map_or("Telegram business rejection".into(), |code| {
                format!("Telegram error {code}")
            }),
        ));
    }
    Err(Failure::new(
        Stage::Unknown,
        "Telegram response missing business confirmation",
    ))
}

pub fn telegram_check(settings: &Settings, env: &Environment) -> Value {
    let credentials = telegram(settings, env);
    let mut result = credentials.diagnostics.clone();
    result["stage"] = json!("getMe");
    let checked = telegram_method(&credentials, "getMe", json!({})).and_then(|identity| {
        result["botUsername"] = json!(identity["username"].as_str().unwrap_or_default());
        result["stage"] = json!("getChat");
        if credentials.chat.is_empty() {
            return Err(Failure::config("Telegram Chat ID is not configured."));
        }
        telegram_method(&credentials, "getChat", json!({"chat_id":credentials.chat}))
    });
    result["ok"] = json!(checked.is_ok());
    if let Err(error) = checked {
        result["error"] = json!(error.message);
    }
    result
}

fn telegram_send(
    cfg: &Settings,
    env: &Environment,
    note: &Notification,
    text: &Rendered,
) -> Result<Option<String>, Failure> {
    let credentials = telegram(cfg, env);
    if credentials.chat.is_empty() {
        return Err(Failure::config("Telegram Chat ID is not configured."));
    }
    let (heading, detail) = if text.has_summary {
        ("AI 摘要", text.task.trim())
    } else if !note.task.output.trim().is_empty() {
        ("AI 原文", note.task.output.trim())
    } else {
        ("任务", note.task.title.trim())
    };
    let title = truncate(&text.title, 256, "\n… [内容已截断]");
    let body = truncate(
        &format!("{}\n\n{heading}\n{detail}", text.meta),
        4096 - title.encode_utf16().count() - 2,
        "\n… [内容已截断]",
    );
    let mut outcome = telegram_method(
        &credentials,
        "sendMessage",
        json!({
            "chat_id":credentials.chat,"text":format!("<b>{}</b>\n\n{}", escape_html(&title), markdown(&body)),
            "parse_mode":"HTML","disable_web_page_preview":true
        }),
    );
    if outcome
        .as_ref()
        .is_err_and(|error| error.message == TELEGRAM_PARSE)
    {
        outcome = telegram_method(
            &credentials,
            "sendMessage",
            json!({
                "chat_id":credentials.chat,"text":format!("{title}\n\n{body}"),"disable_web_page_preview":true
            }),
        );
    }
    outcome
        .map(|value| value["message_id"].as_u64().map(|id| id.to_string()))
        .map_err(|mut error| {
            if error.message == TELEGRAM_UNAUTHORIZED {
                error.message.push_str(&format!(
                    " Credential source: {}. Run \"telegram-check\".",
                    credentials.diagnostics
                ));
            }
            error
        })
}

pub(super) fn truncate(text: &str, limit: usize, suffix: &str) -> String {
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

fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn markdown(text: &str) -> String {
    static TOKENS: OnceLock<Regex> = OnceLock::new();
    let regex = TOKENS.get_or_init(|| Regex::new(
        r"(?m)\x60{3}[^\n]*\n(?<pre>[\s\S]*?)(?:\x60{3}|\z)|\x60(?<code>[^\x60\n]+)\x60|\[(?<label>[^\]\n]+)\]\((?<url>https?://[^\s)]+)\)|\*\*(?<bold>[^\n]+?)\*\*|__(?<strong>[^\n]+?)__|~~(?<strike>[^\n]+?)~~|\*(?<italic>[^*\n]+)\*|_(?<em>[^_\n]+)_|^#{1,6} +(?<heading>.+)$"
    ).expect("static Markdown pattern"));
    let mut html = String::new();
    let mut offset = 0;
    for capture in regex.captures_iter(text) {
        let token = capture.get(0).expect("match");
        html.push_str(&escape_html(&text[offset..token.start()]));
        if let (Some(label), Some(url)) = (capture.name("label"), capture.name("url")) {
            html.push_str(&format!(
                "<a href=\"{}\">{}</a>",
                escape_html(url.as_str()).replace('"', "&quot;"),
                escape_html(label.as_str())
            ));
        } else if let Some((part, tag)) = [
            ("pre", "pre"),
            ("code", "code"),
            ("bold", "b"),
            ("strong", "b"),
            ("strike", "s"),
            ("italic", "i"),
            ("em", "i"),
            ("heading", "b"),
        ]
        .iter()
        .find_map(|(name, tag)| capture.name(name).map(|part| (part, tag)))
        {
            html.push_str(&format!("<{tag}>{}</{tag}>", escape_html(part.as_str())));
        }
        offset = token.end();
    }
    html.push_str(&escape_html(&text[offset..]));
    html
}

fn email(
    cfg: &Settings,
    env: &Environment,
    note: &Notification,
    text: &Rendered,
) -> Result<String, Failure> {
    use lettre::{
        transport::smtp::{
            authentication::Credentials,
            client::{Tls, TlsParameters},
        },
        Message, SmtpTransport, Transport,
    };
    let get = |key, name, variable| cfg.channel_value(env, "email", key, name, variable);
    let host = get("host", "hostEnv", "EMAIL_HOST");
    let user = get("user", "userEnv", "EMAIL_USER");
    let pass = get("pass", "passEnv", "EMAIL_PASS");
    let from = get("from", "fromEnv", "EMAIL_FROM");
    let to = get("to", "toEnv", "EMAIL_TO");
    let from = if from.is_empty() { &user } else { &from };
    if host.is_empty() || user.is_empty() || pass.is_empty() || from.is_empty() || to.is_empty() {
        return Err(Failure::config(
            "邮箱参数未配置完整（host/user/pass/from/to）",
        ));
    }
    let channel = &cfg.value()["channels"]["email"];
    let port = env
        .nonempty(cfg.env_name("email", "portEnv", "EMAIL_PORT"))
        .and_then(|v| v.parse::<u16>().ok())
        .or_else(|| number(&channel["port"]).map(|n| n as u16))
        .filter(|p| *p > 0)
        .unwrap_or(465);
    let secure = env
        .nonempty(cfg.env_name("email", "secureEnv", "EMAIL_SECURE"))
        .and_then(bool_text)
        .or_else(|| channel["secure"].as_bool())
        .unwrap_or(port == 465);
    let tls = if secure || channel["startTls"] != "disabled" {
        let parameters = TlsParameters::new(host.clone())
            .map_err(|_| Failure::config("invalid SMTP TLS hostname"))?;
        if secure {
            Tls::Wrapper(parameters)
        } else if channel["startTls"] == "required" {
            Tls::Required(parameters)
        } else {
            Tls::Opportunistic(parameters)
        }
    } else {
        Tls::None
    };
    let id: String = note
        .event_id
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-')
        .take(80)
        .collect();
    let message_id = format!("<{id}-{}@ai-cli-notify.local>", note.timestamp);
    let mut builder = Message::builder()
        .from(
            from.parse()
                .map_err(|_| Failure::config("invalid SMTP sender"))?,
        )
        .subject(&text.title)
        .message_id(Some(message_id.clone()));
    for recipient in to.split(',') {
        builder = builder.to(recipient
            .trim()
            .parse()
            .map_err(|_| Failure::config("invalid SMTP recipient"))?);
    }
    let message = builder
        .body(text.meta.clone())
        .map_err(|_| Failure::config("invalid SMTP message"))?;
    let transport = SmtpTransport::builder_dangerous(&host)
        .port(port)
        .tls(tls)
        .timeout(Some(timeout(cfg, "email")))
        .credentials(Credentials::new(user, pass))
        .build();
    transport.send(&message).map_err(|error| {
        if let Some(status) = error.status() {
            Failure::new(
                Stage::Rejected,
                format!("SMTP rejected the message ({status})"),
            )
        } else if error.is_timeout() {
            Failure::new(Stage::Unknown, "SMTP timeout")
        } else {
            Failure::new(Stage::Unknown, "SMTP transport failed")
        }
    })?;
    Ok(message_id)
}
