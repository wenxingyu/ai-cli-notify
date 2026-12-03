use super::Rendered;
use notify_config::{bool_text, number, string, truthy, Environment, Settings};
use notify_types::{Notification, NotificationKind};
use serde_json::{json, Value};
use std::{io::Read, time::Duration};
use url::Url;

pub(super) fn send(
    channel: &str,
    cfg: &Settings,
    env: &Environment,
    note: &Notification,
    text: &Rendered,
) -> Result<(), String> {
    match channel {
        "webhook" => webhook(cfg, env, note, text),
        "gotify" => gotify(cfg, env, note, text),
        "telegram" => telegram_send(cfg, env, note, text),
        "email" => email(cfg, env, text),
        _ => Err("unknown channel".into()),
    }
}

fn http_agent(timeout_ms: u64, proxy: Option<&str>) -> Result<ureq::Agent, String> {
    let mut builder = ureq::AgentBuilder::new()
        .timeout(Duration::from_millis(timeout_ms))
        .redirects(0);
    if let Some(proxy) = proxy {
        builder =
            builder.proxy(ureq::Proxy::new(proxy).map_err(|_| "Invalid HTTP(S) proxy".to_owned())?);
    }
    Ok(builder.build())
}
fn endpoint(input: &str) -> Result<Url, String> {
    Url::parse(input)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some())
        .ok_or_else(|| "invalid HTTP endpoint".into())
}

fn post(
    agent: &ureq::Agent,
    url: &Url,
    body: &Value,
    headers: &[(&str, &str)],
) -> Result<(u16, String), String> {
    let mut req = agent.post(url.as_str());
    for (name, value) in headers {
        req = req.set(name, value);
    }
    let response = match req.send_json(body) {
        Ok(response) | Err(ureq::Error::Status(_, response)) => response,
        Err(ureq::Error::Transport(error)) => {
            let timeout = error.to_string().to_ascii_lowercase().contains("timed out");
            return Err(if timeout { "timeout" } else { "network_error" }.into());
        }
    };
    let status = response.status();
    let mut raw = String::new();
    response
        .into_reader()
        .take(4 * 1024 * 1024)
        .read_to_string(&mut raw)
        .map_err(|_| "failed to read response".to_owned())?;
    Ok((status, raw))
}
fn success(status: u16) -> bool {
    (200..300).contains(&status)
}

fn webhook(
    cfg: &Settings,
    env: &Environment,
    note: &Notification,
    text: &Rendered,
) -> Result<(), String> {
    let urls = cfg.webhook_urls(env, &note.source);
    if urls.is_empty() {
        return Err("未配置WEBHOOK_URLS".into());
    }
    let agent = http_agent(10_000, None)?;
    let mut errors = Vec::new();
    for url in urls {
        if let Err(error) = send_webhook(cfg, env, note, text, &agent, &url) {
            errors.push(error);
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join(" / "))
    }
}
fn send_webhook(
    cfg: &Settings,
    env: &Environment,
    note: &Notification,
    text: &Rendered,
    agent: &ureq::Agent,
    url: &str,
) -> Result<(), String> {
    let url = endpoint(url)?;
    let host = url.host_str().unwrap_or_default();
    let feishu = ["feishu.cn", "larksuite.com"]
        .iter()
        .any(|domain| host == *domain || host.ends_with(&format!(".{domain}")));
    let dingtalk = host == "oapi.dingtalk.com";
    let wecom = host == "qyapi.weixin.qq.com";
    let channel = &cfg.value()["channels"]["webhook"];
    let card = feishu
        && env
            .get(cfg.env_name("webhook", "useFeishuCardEnv", "WEBHOOK_USE_FEISHU_CARD"))
            .and_then(bool_text)
            .or_else(|| {
                env.nonempty("WEBHOOK_FORMAT")
                    .map(|v| matches!(v.to_ascii_lowercase().as_str(), "card" | "interactive"))
            })
            .unwrap_or_else(|| truthy(&channel["useFeishuCard"]));
    let include = env
        .get(cfg.env_name(
            "webhook",
            "includeOutputWhenSummaryEnv",
            "WEBHOOK_INCLUDE_OUTPUT_WHEN_SUMMARY",
        ))
        .and_then(bool_text)
        .unwrap_or_else(|| truthy(&channel["includeOutputWhenSummary"]));
    let max = env
        .nonempty(cfg.env_name("webhook", "outputMaxLengthEnv", "WEBHOOK_OUTPUT_MAX_LENGTH"))
        .and_then(|n| n.parse::<usize>().ok())
        .or_else(|| number(&channel["outputMaxLength"]).map(|n| n as usize))
        .unwrap_or(3000);
    let mut message = text.meta.clone();
    if !text.title.contains("AI提醒") && !message.contains("AI提醒") {
        message.push_str("\nAI提醒");
    }
    if text.has_summary {
        message.push_str(&format!("\nAI 摘要：{}", text.task));
    }
    if (!text.has_summary || include) && !note.task.output.is_empty() {
        let output: String = note
            .task
            .output
            .chars()
            .take(if card { usize::MAX } else { max })
            .collect();
        message.push_str(&format!("\n{output}"));
    }
    let payload = if card {
        let template = string(&channel["cardTemplatePath"])
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .filter(Value::is_object);
        let mut card = template.unwrap_or_else(
            || json!({"header":{"title":{"tag":"plain_text","content":text.title}}}),
        );
        if let Some(fields) = card.as_object_mut() {
            let key = fields.entry("elements").or_insert_with(|| json!([]));
            if let Some(list) = key.as_array_mut() {
                list.push(json!({"tag":"markdown","content":message}));
            }
        }
        json!({"msg_type":"interactive","card":card})
    } else if dingtalk || wecom {
        json!({"msgtype":"text","text":{"content":format!("{}\n{}",text.title,message)}})
    } else {
        json!({"msg_type":"post","content":{"post":{"zh_cn":{"title":text.title,"content":[[{"tag":"text","text":message}]]}}}})
    };
    let mut attempt = 0;
    loop {
        let (status, raw) = post(agent, &url, &payload, &[])?;
        if (status == 429 || status >= 500) && attempt < 2 {
            attempt += 1;
            std::thread::sleep(Duration::from_millis(500 * attempt));
            continue;
        }
        if !success(status) {
            return Err(format!("HTTP {status}"));
        }
        let response = serde_json::from_str::<Value>(&raw).unwrap_or(Value::Null);
        let business = if feishu {
            response["code"].as_i64()
        } else if dingtalk || wecom {
            response["errcode"].as_i64()
        } else {
            None
        };
        return match business.filter(|code| *code != 0) {
            Some(code) => Err(format!("provider error {code}")),
            None => Ok(()),
        };
    }
}

fn gotify(
    cfg: &Settings,
    env: &Environment,
    note: &Notification,
    text: &Rendered,
) -> Result<(), String> {
    let root = cfg.channel_value(env, "gotify", "url", "urlEnv", "GOTIFY_URL");
    let token = cfg.channel_value(env, "gotify", "appToken", "appTokenEnv", "GOTIFY_APP_TOKEN");
    if root.is_empty() || token.is_empty() {
        return Err("未配置 Gotify".into());
    }
    let mut url = endpoint(&root)?
        .join("/message")
        .map_err(|_| "Gotify URL 无效".to_owned())?;
    url.query_pairs_mut().append_pair("token", &token);
    let lang = cfg.value()["ui"]["language"].as_str().unwrap_or("");
    let english = lang.to_lowercase().starts_with("en");
    let (key, default, suffix) = match note.kind {
        NotificationKind::Complete => ("complete", 5, ""),
        NotificationKind::Confirm => (
            "confirm",
            8,
            if english {
                " · Needs confirmation"
            } else {
                " · 待确认"
            },
        ),
        NotificationKind::Error => ("error", 10, if english { " · Failed" } else { " · 失败" }),
    };
    let priority = cfg.value()["channels"]["gotify"]["priority"][key]
        .as_i64()
        .unwrap_or(default);
    let title = format!("[{}] {}{suffix}", text.source, text.project)
        .trim()
        .chars()
        .take(80)
        .collect::<String>();
    let (status, _) = post(
        &http_agent(10_000, None)?,
        &url,
        &json!({"title":title,"message":format!("{}\n\n{}",text.task,text.meta),"priority":priority}),
        &[],
    )?;
    if success(status) {
        Ok(())
    } else {
        Err(format!("Gotify 返回错误: HTTP {status}"))
    }
}

struct Telegram {
    token: String,
    chat: String,
    proxy: Option<String>,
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
    let diagnostics = json!({
        "tokenSource":env.describe(token_name,json_token.is_some()), "chatIdSource":env.describe(chat_name,json_chat.is_some()),
        "settingsTokenOverridden":env.nonempty(token_name).zip(json_token).is_some_and(|(a,b)| a!=b),
        "proxyEnabled":proxy.is_some()
    });
    Telegram {
        token,
        chat,
        proxy,
        diagnostics,
    }
}
fn telegram_method(credentials: &Telegram, method: &str, body: Value) -> Result<Value, String> {
    if credentials.token.is_empty() {
        return Err("Telegram Bot Token is not configured.".into());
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
        return Err("Telegram Bot Token format is invalid.".into());
    }
    let url = endpoint(&format!(
        "https://api.telegram.org/bot{}/{method}",
        credentials.token
    ))?;
    let (status, raw) = post(
        &http_agent(10_000, credentials.proxy.as_deref())?,
        &url,
        &body,
        &[],
    )?;
    let value: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
    if status == 401 || value["error_code"] == 401 {
        return Err("Telegram rejected the Bot Token (401 Unauthorized).".into());
    }
    if success(status) && value["ok"] == true {
        return Ok(value["result"].clone());
    }
    let error = string(&value["description"])
        .map(|s| s.replace(&credentials.token, "[redacted]"))
        .unwrap_or_else(|| format!("Telegram 返回错误: HTTP {status}"));
    Err(error)
}
pub fn telegram_check(settings: &Settings, env: &Environment) -> Value {
    let credentials = telegram(settings, env);
    let mut result = credentials.diagnostics.clone();
    result["stage"] = json!("getMe");
    let checked = telegram_method(&credentials, "getMe", json!({})).and_then(|identity| {
        result["botUsername"] = json!(identity["username"].as_str().unwrap_or_default());
        result["stage"] = json!("getChat");
        if credentials.chat.is_empty() {
            return Err("Telegram Chat ID is not configured.".into());
        }
        telegram_method(&credentials, "getChat", json!({"chat_id":credentials.chat}))
    });
    result["ok"] = json!(checked.is_ok());
    result["error"] = json!(checked.err());
    result
}
fn telegram_send(
    cfg: &Settings,
    env: &Environment,
    note: &Notification,
    text: &Rendered,
) -> Result<(), String> {
    let credentials = telegram(cfg, env);
    if credentials.chat.is_empty() {
        return Err("Telegram Chat ID is not configured.".into());
    }
    let original = if text.has_summary {
        &text.task
    } else if note.task.output.is_empty() {
        &note.task.title
    } else {
        &note.task.output
    };
    let message = format!("{}\n\n{}\n\n{}", text.title, text.meta, original);
    let short: String = message
        .chars()
        .scan(0usize, |len, ch| {
            *len += ch.len_utf16();
            (*len <= 4096).then_some(ch)
        })
        .collect();
    telegram_method(
        &credentials,
        "sendMessage",
        json!({"chat_id":credentials.chat,"text":short,"disable_web_page_preview":true}),
    )
    .map(|_| ())
}

fn email(cfg: &Settings, env: &Environment, text: &Rendered) -> Result<(), String> {
    use lettre::{transport::smtp::authentication::Credentials, Message, SmtpTransport, Transport};
    let get = |key: &str, name: &str, variable: &str| {
        cfg.channel_value(env, "email", key, name, variable)
    };
    let host = get("host", "hostEnv", "EMAIL_HOST");
    let user = get("user", "userEnv", "EMAIL_USER");
    let pass = get("pass", "passEnv", "EMAIL_PASS");
    let mut from = get("from", "fromEnv", "EMAIL_FROM");
    if from.is_empty() {
        from.clone_from(&user);
    }
    let to = get("to", "toEnv", "EMAIL_TO");
    if host.is_empty() || from.is_empty() || to.is_empty() {
        return Err("未配置 SMTP".into());
    }
    let channel = &cfg.value()["channels"]["email"];
    let port = env
        .nonempty(cfg.env_name("email", "portEnv", "EMAIL_PORT"))
        .and_then(|v| v.parse::<u16>().ok())
        .or_else(|| number(&channel["port"]).map(|n| n as u16))
        .unwrap_or(465);
    let secure = env
        .nonempty(cfg.env_name("email", "secureEnv", "EMAIL_SECURE"))
        .and_then(bool_text)
        .or_else(|| channel["secure"].as_bool())
        .unwrap_or(port == 465);
    let builder = if secure {
        SmtpTransport::relay(&host).map_err(|_| "invalid SMTP hostname".to_owned())?
    } else {
        SmtpTransport::builder_dangerous(&host)
    };
    let mut builder = builder.port(port).timeout(Some(Duration::from_secs(10)));
    if !user.is_empty() {
        builder = builder.credentials(Credentials::new(user, pass));
    }
    let mut message = Message::builder()
        .from(from.parse().map_err(|_| "invalid SMTP sender".to_owned())?)
        .subject(&text.title);
    for recipient in to.split(',') {
        message = message.to(recipient
            .trim()
            .parse()
            .map_err(|_| "invalid SMTP recipient".to_owned())?);
    }
    let message = message
        .body(text.meta.clone())
        .map_err(|_| "invalid SMTP message".to_owned())?;
    builder
        .build()
        .send(&message)
        .map(|_| ())
        .map_err(|_| "SMTP delivery failed".into())
}

pub fn summary(cfg: &Settings, env: &Environment, task: &str, user: &str, output: &str) -> Value {
    let cfg = &cfg.value()["summary"];
    if !env
        .get("SUMMARY_ENABLED")
        .and_then(bool_text)
        .unwrap_or_else(|| truthy(&cfg["enabled"]))
    {
        return json!({"ok":false,"error":"disabled"});
    }
    let get = |key: &str, env_key: &str| env.nonempty(env_key).or_else(|| string(&cfg[key]));
    let raw_base = get("apiUrl", "SUMMARY_API_URL");
    let supplied = get("provider", "SUMMARY_PROVIDER")
        .unwrap_or("openai")
        .to_ascii_lowercase();
    let provider = match supplied.as_str() {
        "gemini" => "google",
        "anthropic" | "google" | "qwen" | "deepseek" => supplied.as_str(),
        _ => "openai",
    };
    let (base, default_model, suffix) = match provider {
        "anthropic" => (
            "https://api.anthropic.com",
            "claude-3-haiku-20240307",
            "v1/messages",
        ),
        "google" => (
            "https://generativelanguage.googleapis.com",
            "gemini-1.5-flash",
            "v1beta",
        ),
        "qwen" => (
            "https://dashscope.aliyuncs.com/compatible-mode",
            "qwen-turbo",
            "v1/chat/completions",
        ),
        "deepseek" => (
            "https://api.deepseek.com",
            "deepseek-chat",
            "v1/chat/completions",
        ),
        _ => (
            "https://api.openai.com",
            "gpt-4o-mini",
            "v1/chat/completions",
        ),
    };
    let model = get("model", "SUMMARY_MODEL").unwrap_or(default_model);
    let key = get("apiKey", "SUMMARY_API_KEY").unwrap_or_default();
    let Ok(mut url) = endpoint(raw_base.unwrap_or(base)) else {
        return json!({"ok":false,"error":"invalid_request"});
    };
    let google_url_key = provider == "google" && url.query_pairs().any(|(k, _)| k == "key");
    if key.is_empty() && !google_url_key {
        return json!({"ok":false,"error":"missing_api_key"});
    }
    let old = url.path().trim_end_matches('/');
    let path = if provider == "google" && !old.contains(":generateContent") {
        let prefix = if old.ends_with("/v1beta") || old.ends_with("/v1") {
            old.to_owned()
        } else {
            format!("{old}/v1beta")
        };
        format!("{prefix}/models/{model}:generateContent")
    } else if old.ends_with("/chat/completions")
        || old.ends_with("/messages")
        || provider == "google"
    {
        old.to_owned()
    } else if old.ends_with("/v1") {
        format!("{old}/{}", suffix.trim_start_matches("v1/"))
    } else {
        format!("{old}/{suffix}")
    };
    url.set_path(&path);
    let max_tokens = get("maxTokens", "SUMMARY_MAX_TOKENS")
        .and_then(|val| val.parse::<u64>().ok())
        .or_else(|| number(&cfg["maxTokens"]).map(|n| n as u64))
        .unwrap_or(200)
        .max(1);
    let timeout = get("timeoutMs", "SUMMARY_TIMEOUT_MS")
        .and_then(|val| val.parse::<u64>().ok())
        .or_else(|| number(&cfg["timeoutMs"]).map(|n| n as u64))
        .filter(|n| !matches!(n, 1200 | 15000))
        .unwrap_or(30_000)
        .max(200);
    let prompt = get("prompt", "SUMMARY_PROMPT").unwrap_or("用一句话简要总结任务和结果。");
    let user_text = format!("任务：{task}\n用户：{user}\n输出：{output}");
    let bearer = format!("Bearer {key}");
    let (body, headers) = match provider {
        "anthropic" => (
            json!({"model":model,"system":prompt,"messages":[{"role":"user","content":user_text}],"max_tokens":max_tokens}),
            vec![("x-api-key", key), ("anthropic-version", "2023-06-01")],
        ),
        "google" => (
            json!({"systemInstruction":{"parts":[{"text":prompt}]},"contents":[{"role":"user","parts":[{"text":user_text}]}],"generationConfig":{"maxOutputTokens":max_tokens}}),
            if google_url_key {
                Vec::new()
            } else {
                vec![("x-goog-api-key", key)]
            },
        ),
        _ => (
            json!({"model":model,"messages":[{"role":"system","content":prompt},{"role":"user","content":user_text}],"max_tokens":max_tokens}),
            vec![("Authorization", bearer.as_str())],
        ),
    };
    let response = http_agent(timeout, None).and_then(|agent| post(&agent, &url, &body, &headers));
    let (status, raw) = match response {
        Ok(response) => response,
        Err(error) => return json!({"ok":false,"error":error}),
    };
    if !success(status) {
        return json!({"ok":false,"error":"http_error","status":status});
    }
    let decoded = serde_json::from_str::<Value>(&raw);
    let answer = match decoded {
        Ok(value) => summary_content(provider, &value, false),
        Err(_) if raw.lines().any(|line| line.starts_with("data:")) => raw
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
            .map(|part| summary_content(provider, &part, true))
            .collect(),
        Err(_) => return json!({"ok":false,"error":"invalid_json","status":status}),
    };
    let answer = answer.trim();
    if answer.is_empty() {
        json!({"ok":false,"error":"empty_summary","status":status})
    } else {
        json!({"ok":true,"summary":answer,"status":status})
    }
}
fn summary_content(provider: &str, body: &Value, stream: bool) -> String {
    let pieces = |value: &Value| {
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v["text"].as_str())
            .collect::<String>()
    };
    match provider {
        "anthropic" if stream => body["delta"]["text"].as_str().unwrap_or_default().into(),
        "anthropic" => pieces(&body["content"]),
        "google" => pieces(&body["candidates"][0]["content"]["parts"]),
        _ => body["choices"][0][if stream { "delta" } else { "message" }]["content"]
            .as_str()
            .unwrap_or_default()
            .into(),
    }
}
