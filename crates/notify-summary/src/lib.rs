//! Optional model requests behind a bounded worker pool.
use notify_config::{bool_text, number, string, truthy, Environment, Settings};
use serde_json::{json, Value};
use std::{
    io::{self, Read},
    sync::{
        mpsc::{self, Receiver, SyncSender},
        Arc, Mutex, OnceLock,
    },
    time::Duration,
};
use url::Url;

const MAX_BODY: u64 = 2 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Provider {
    OpenAi,
    Anthropic,
    Google,
    DeepSeek,
    Qwen,
}

impl Provider {
    fn select(name: Option<&str>, url: Option<&str>) -> Self {
        match name.unwrap_or_default().to_ascii_lowercase().as_str() {
            "anthropic" | "claude" => Self::Anthropic,
            "google" | "gemini" => Self::Google,
            "deepseek" => Self::DeepSeek,
            "qwen" | "dashscope" => Self::Qwen,
            "openai" => Self::OpenAi,
            _ => match url
                .and_then(|s| Url::parse(s).ok())
                .and_then(|u| u.host_str().map(str::to_owned))
                .as_deref()
            {
                Some("api.anthropic.com") => Self::Anthropic,
                Some("generativelanguage.googleapis.com") => Self::Google,
                Some("api.deepseek.com") => Self::DeepSeek,
                Some("dashscope.aliyuncs.com") => Self::Qwen,
                _ => Self::OpenAi,
            },
        }
    }
    fn defaults(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::OpenAi => (
                "https://api.openai.com",
                "gpt-4o-mini",
                "/v1/chat/completions",
            ),
            Self::Anthropic => (
                "https://api.anthropic.com",
                "claude-3-haiku-20240307",
                "/v1/messages",
            ),
            Self::Google => (
                "https://generativelanguage.googleapis.com",
                "gemini-1.5-flash",
                "/v1beta",
            ),
            Self::DeepSeek => (
                "https://api.deepseek.com",
                "deepseek-chat",
                "/v1/chat/completions",
            ),
            Self::Qwen => (
                "https://dashscope.aliyuncs.com/compatible-mode",
                "qwen-turbo",
                "/v1/chat/completions",
            ),
        }
    }
}

struct Request {
    provider: Provider,
    url: Url,
    key: String,
    body: Value,
    timeout: Duration,
}

#[derive(Debug, Clone)]
pub struct SummaryResult {
    pub text: Option<String>,
    pub error: Option<&'static str>,
    pub status: Option<u16>,
}
impl SummaryResult {
    fn failed(error: &'static str, status: Option<u16>) -> Self {
        Self {
            text: None,
            error: Some(error),
            status,
        }
    }
    pub fn json(&self) -> Value {
        let mut out = json!({"ok": self.text.is_some()});
        if let Some(text) = &self.text {
            out["summary"] = json!(text);
        }
        if let Some(error) = self.error {
            out["error"] = json!(error);
        }
        if let Some(status) = self.status {
            out["status"] = json!(status);
        }
        out
    }
}

pub fn summary(cfg: &Settings, env: &Environment, task: &str, user: &str, output: &str) -> Value {
    prepare(cfg, env, task, user, output, "")
        .map_or_else(
            |error| SummaryResult::failed(error, None),
            |request| execute(&request),
        )
        .json()
}

type Job = (Request, SyncSender<SummaryResult>);
static WORKERS: OnceLock<Option<SyncSender<Job>>> = OnceLock::new();
pub struct Ticket(Receiver<SummaryResult>);
impl Ticket {
    pub fn result(&self, wait: Duration) -> Option<SummaryResult> {
        if wait.is_zero() {
            self.0.try_recv().ok()
        } else {
            self.0.recv_timeout(wait).ok()
        }
    }
}

pub fn enqueue(
    cfg: &Settings,
    env: &Environment,
    task: &str,
    user: &str,
    output: &str,
    context: &str,
) -> Result<Ticket, SummaryResult> {
    let request = prepare(cfg, env, task, user, output, context)
        .map_err(|error| SummaryResult::failed(error, None))?;
    let sender = WORKERS
        .get_or_init(worker_pool)
        .as_ref()
        .ok_or_else(|| SummaryResult::failed("worker_unavailable", None))?;
    let (send, receive) = mpsc::sync_channel(1);
    sender.try_send((request, send)).map_err(|error| {
        let code = match error {
            mpsc::TrySendError::Full(_) => "queue_full",
            mpsc::TrySendError::Disconnected(_) => "worker_unavailable",
        };
        SummaryResult::failed(code, None)
    })?;
    Ok(Ticket(receive))
}

fn worker_pool() -> Option<SyncSender<Job>> {
    let (send, recv) = mpsc::sync_channel::<Job>(8);
    let recv = Arc::new(Mutex::new(recv));
    let mut started = 0;
    for _ in 0..2 {
        let recv = recv.clone();
        if std::thread::Builder::new()
            .name("notify-summary".into())
            .spawn(move || loop {
                let job = recv.lock().expect("summary receiver").recv();
                let Ok((request, result)) = job else { break };
                let _ = result.send(execute(&request));
            })
            .is_ok()
        {
            started += 1;
        }
    }
    (started > 0).then_some(send)
}

fn prepare(
    settings: &Settings,
    env: &Environment,
    task: &str,
    user: &str,
    output: &str,
    context: &str,
) -> Result<Request, &'static str> {
    let cfg = &settings.value()["summary"];
    if !env
        .get("SUMMARY_ENABLED")
        .and_then(bool_text)
        .unwrap_or_else(|| truthy(&cfg["enabled"]))
    {
        return Err("disabled");
    }
    let get = |key: &str, variable: &str| env.nonempty(variable).or_else(|| string(&cfg[key]));
    let url = get("apiUrl", "SUMMARY_API_URL");
    let provider = Provider::select(get("provider", "SUMMARY_PROVIDER"), url);
    let (base, default_model, _) = provider.defaults();
    let model = get("model", "SUMMARY_MODEL").unwrap_or(default_model);
    let url = resolve_url(provider, url.unwrap_or(base), model).ok_or("invalid_request")?;
    let key = get("apiKey", "SUMMARY_API_KEY")
        .unwrap_or_default()
        .to_owned();
    let google_key = provider == Provider::Google
        && url
            .query_pairs()
            .any(|(key, val)| matches!(key.as_ref(), "api_key" | "key") && !val.is_empty());
    if key.is_empty() && !google_key {
        return Err("missing_api_key");
    }
    let numeric = |key: &str, var: &str, default: u64| {
        env.nonempty(var)
            .and_then(|s| s.parse::<f64>().ok())
            .or_else(|| number(&cfg[key]))
            .filter(|n| n.is_finite() && *n > 0.0)
            .map_or(default, |n| n as u64)
    };
    let max_tokens = numeric("maxTokens", "SUMMARY_MAX_TOKENS", 200).clamp(1, 8192);
    let timeout = match numeric("timeoutMs", "SUMMARY_TIMEOUT_MS", 30_000) {
        1200 | 15_000 => 30_000,
        value => value.clamp(200, 120_000),
    };
    let is_en = settings.value()["ui"]["language"]
        .as_str()
        .is_some_and(|v| v.to_ascii_lowercase().starts_with("en"));
    let prompt = get("prompt", "SUMMARY_PROMPT").unwrap_or(if is_en {
        "You are a technical assistant. Summarize the task and outcome in one short sentence (<=120 chars). Output only the summary."
    } else {
        "你是一个技术助手。请根据任务与执行结果生成一句简短中文摘要（100字以内），只输出摘要本身。"
    });
    let fields = [
        ("Task", task, 200),
        ("User", user, 800),
        ("Output", output, 1200),
        (
            "Context",
            if output.trim().is_empty() {
                context
            } else {
                ""
            },
            240,
        ),
    ];
    let text = fields
        .into_iter()
        .filter(|(_, value, _)| !value.trim().is_empty())
        .map(|(label, value, limit)| format!("{label}: {}", truncate(value.trim(), limit)))
        .collect::<Vec<_>>()
        .join("\n");
    if text.is_empty() {
        return Err("empty_content");
    }
    let body = match provider {
        Provider::Anthropic => {
            json!({"model":model,"max_tokens":max_tokens,"temperature":0.4,"system":prompt,"messages":[{"role":"user","content":text}]})
        }
        Provider::Google => {
            json!({"systemInstruction":{"parts":[{"text":prompt}]},"contents":[{"role":"user","parts":[{"text":text}]}],"generationConfig":{"maxOutputTokens":max_tokens,"temperature":0.4}})
        }
        _ => {
            json!({"model":model,"messages":[{"role":"system","content":prompt},{"role":"user","content":text}],"temperature":0.4,"max_tokens":max_tokens,"stream":false})
        }
    };
    Ok(Request {
        provider,
        url,
        key,
        body,
        timeout: Duration::from_millis(timeout),
    })
}

fn resolve_url(provider: Provider, input: &str, model: &str) -> Option<Url> {
    let preserve = input.ends_with('#') || input.ends_with('/');
    let raw = input
        .strip_suffix('#')
        .unwrap_or_else(|| input.trim_end_matches('/'));
    let mut url = Url::parse(&raw.replace("{model}", model)).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    url.set_fragment(None);
    let path = url.path().trim_end_matches('/');
    let endpoint = match provider {
        Provider::Google => {
            path.ends_with(":generateContent") || path.ends_with(":streamGenerateContent")
        }
        Provider::Anthropic => path.ends_with("/messages"),
        _ => path.ends_with("/chat/completions"),
    };
    if !endpoint && !preserve {
        let (_, _, suffix) = provider.defaults();
        let built = if provider == Provider::Google {
            let version = if path.ends_with("/v1beta") || path.ends_with("/v1") {
                ""
            } else {
                suffix
            };
            format!("{path}{version}/models/{model}:generateContent")
        } else if path.ends_with("/v1") {
            format!("{path}{}", suffix.trim_start_matches("/v1"))
        } else if provider == Provider::Qwen && path.is_empty() {
            format!("/compatible-mode{suffix}")
        } else {
            format!("{path}{suffix}")
        };
        url.set_path(&built);
    }
    Some(url)
}

fn execute(request: &Request) -> SummaryResult {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(request.timeout))
        .timeout_connect(Some(request.timeout.min(Duration::from_secs(3))))
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .proxy(None)
        .build()
        .into();
    let mut req = agent.post(request.url.as_str());
    match request.provider {
        Provider::Anthropic => {
            req = req
                .header("x-api-key", request.key.as_str())
                .header("anthropic-version", "2023-06-01")
        }
        Provider::Google if !request.key.is_empty() => {
            req = req.header("x-goog-api-key", request.key.as_str())
        }
        Provider::Google => (),
        _ => req = req.header("Authorization", format!("Bearer {}", request.key)),
    }
    let response = match req.send_json(&request.body) {
        Ok(response) => response,
        Err(error) => {
            let code = if matches!(&error, ureq::Error::Timeout(_))
                || matches!(&error,
                ureq::Error::Io(source) if matches!(source.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock))
            {
                "timeout"
            } else {
                "network_error"
            };
            return SummaryResult::failed(code, None);
        }
    };
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return SummaryResult::failed("http_error", Some(status));
    }
    let mut raw = String::new();
    match response
        .into_body()
        .into_reader()
        .take(MAX_BODY + 1)
        .read_to_string(&mut raw)
    {
        Ok(n) if n as u64 <= MAX_BODY => (),
        Ok(_) => return SummaryResult::failed("response_too_large", Some(status)),
        Err(error) => {
            let code = if matches!(
                error.kind(),
                io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
            ) {
                "timeout"
            } else {
                "network_error"
            };
            return SummaryResult::failed(code, Some(status));
        }
    }
    let mut safe = match serde_json::from_str::<Value>(&raw) {
        Ok(value) => extract(request.provider, &value, false),
        Err(_) if raw.lines().any(|line| line.starts_with("data:")) => raw
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .filter_map(|line| serde_json::from_str(line.trim()).ok())
            .map(|chunk| extract(request.provider, &chunk, true))
            .collect(),
        Err(_) => return SummaryResult::failed("invalid_json", Some(status)),
    };
    if !request.key.is_empty() {
        safe = safe.replace(&request.key, "[redacted]");
    }
    for (key, token) in request.url.query_pairs() {
        if matches!(key.as_ref(), "key" | "api_key") && !token.is_empty() {
            safe = safe.replace(token.as_ref(), "[redacted]");
        }
    }
    let safe = safe.split_whitespace().collect::<Vec<_>>().join(" ");
    let safe = safe.trim_matches(['"', '\'', '\u{60}', ' ']);
    if safe.is_empty() {
        return SummaryResult::failed("empty_summary", Some(status));
    }
    SummaryResult {
        text: Some(truncate(safe, 160)),
        error: None,
        status: Some(status),
    }
}

fn extract(provider: Provider, value: &Value, stream: bool) -> String {
    let pieces = |parts: &Value| {
        parts
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v["text"].as_str())
            .collect::<String>()
    };
    match provider {
        Provider::Anthropic if stream => value["delta"]["text"].as_str().unwrap_or_default().into(),
        Provider::Anthropic => pieces(&value["content"]),
        Provider::Google => value
            .as_array()
            .into_iter()
            .flatten()
            .chain((!value.is_array()).then_some(value))
            .map(|entry| pieces(&entry["candidates"][0]["content"]["parts"]))
            .collect(),
        _ => {
            let content = &value["choices"][0][if stream { "delta" } else { "message" }]["content"];
            content
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| pieces(content))
        }
    }
}

fn truncate(text: &str, limit: usize) -> String {
    if text.encode_utf16().count() <= limit {
        return text.to_owned();
    }
    let mut count = 0;
    let kept: String = text
        .chars()
        .take_while(|ch| {
            count += ch.len_utf16();
            count < limit
        })
        .collect();
    format!("{kept}…")
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify_config::Paths;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
    };

    #[test]
    fn provider_urls_cover_suffixes_and_explicit_endpoints() {
        for (provider, raw, path) in [
            (
                Provider::OpenAi,
                "https://example.invalid/v1",
                "/v1/chat/completions",
            ),
            (
                Provider::Anthropic,
                "https://example.invalid",
                "/v1/messages",
            ),
            (
                Provider::Anthropic,
                "https://example.invalid/custom#",
                "/custom",
            ),
            (
                Provider::OpenAi,
                "https://example.invalid/custom/#",
                "/custom/",
            ),
            (Provider::OpenAi, "https://example.invalid/keep/", "/keep"),
            (
                Provider::Qwen,
                "https://example.invalid",
                "/compatible-mode/v1/chat/completions",
            ),
            (
                Provider::DeepSeek,
                "https://example.invalid",
                "/v1/chat/completions",
            ),
            (
                Provider::Google,
                "https://example.invalid/v1beta",
                "/v1beta/models/sample:generateContent",
            ),
            (
                Provider::Google,
                "https://example.invalid/v1/models/{model}:streamGenerateContent?alt=sse",
                "/v1/models/sample:streamGenerateContent",
            ),
        ] {
            assert_eq!(resolve_url(provider, raw, "sample").unwrap().path(), path);
        }
        assert!(resolve_url(Provider::OpenAi, "file:///private", "x").is_none());
    }

    #[test]
    fn model_http_dialects_and_sse_are_parsed_with_redacted_failures_and_length_bounds() {
        let probes = [
            ("openai", "/v1/chat/completions", "authorization: bearer fixture-secret",
                r#"{"choices":[{"message":{"content":"  \"summarized result\"  "}}]}"#, "summarized result"),
            ("anthropic", "/v1/messages", "x-api-key: fixture-secret",
                "event: content_block_delta\ndata: {\"delta\":{\"text\":\"streamed \"}}\n\ndata: {\"delta\":{\"text\":\"result\"}}\n\n", "streamed result"),
            ("google", "/v1beta/models/sample:generateContent", "x-goog-api-key: fixture-secret",
                r#"[{"candidates":[{"content":{"parts":[{"text":"gemini "}]}}]},{"candidates":[{"content":{"parts":[{"text":"result"}]}}]}]"#, "gemini result"),
            ("qwen", "/compatible-mode/v1/chat/completions", "authorization: bearer fixture-secret",
                "data: {\"choices\":[{\"delta\":{\"content\":\"qwen result\"}}]}\n\ndata: [DONE]\n", "qwen result"),
            ("deepseek", "/v1/chat/completions", "authorization: bearer fixture-secret",
                r#"{"choices":[{"message":{"content":[{"text":"deepseek result"}]}}]}"#, "deepseek result"),
        ];
        let temp = tempfile::tempdir().unwrap();
        for (provider, path, expected_header, response, expected) in probes {
            let socket = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", socket.local_addr().unwrap());
            let env = Environment::new([
                ("SUMMARY_ENABLED".into(), "true".into()),
                ("SUMMARY_API_KEY".into(), "fixture-secret".into()),
                ("SUMMARY_PROVIDER".into(), provider.into()),
                ("SUMMARY_API_URL".into(), url),
                ("SUMMARY_TIMEOUT_MS".into(), "2000".into()),
                ("SUMMARY_MODEL".into(), "sample".into()),
            ]);
            let paths = Paths::resolve(
                temp.path().to_owned(),
                temp.path().join("ai-reminder"),
                temp.path().to_owned(),
                &env,
                false,
            );
            let cfg = Settings::load(&paths, &env);
            std::thread::scope(|workers| {
                let request =
                    workers.spawn(|| summary(&cfg, &env, "task", "user", &"好".repeat(1600)));
                let (mut conn, _) = socket.accept().unwrap();
                conn.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                let mut reader = BufReader::new(&mut conn);
                let mut start = String::new();
                reader.read_line(&mut start).unwrap();
                assert!(
                    start.starts_with(&format!("POST {path} ")),
                    "{provider}: {start}"
                );
                let mut length = 0;
                let mut matched = false;
                loop {
                    let mut header = String::new();
                    assert_ne!(reader.read_line(&mut header).unwrap(), 0);
                    let header = header.trim().to_ascii_lowercase();
                    if header.is_empty() {
                        break;
                    }
                    matched |= header == expected_header;
                    if let Some(raw) = header.strip_prefix("content-length:") {
                        length = raw.trim().parse().unwrap();
                    }
                }
                let mut input = vec![0; length];
                reader.read_exact(&mut input).unwrap();
                assert!(matched);
                let bytes = String::from_utf8(input).unwrap();
                assert!(bytes.contains("Task: task") && bytes.contains("User: user"));
                assert!(!bytes.contains(&"好".repeat(1201)));
                write!(
                    conn,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
                    response.len()
                )
                .unwrap();
                let result = request.join().unwrap();
                assert_eq!(result["summary"], expected, "{provider}");
            });
        }
        assert_eq!(truncate(&"😀".repeat(100), 160).encode_utf16().count(), 159);
    }
}
