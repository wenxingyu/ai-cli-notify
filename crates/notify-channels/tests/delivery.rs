use notify_channels::{submit, telegram_check, DeliveryRequest, Stage};
use notify_config::{Environment, Paths, Settings};
use notify_state::Store;
use notify_types::{now_ms, Notification, NotificationKind, Origin, Task};
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{mpsc, Arc},
    time::{Duration, Instant},
};

struct Harness {
    _home: tempfile::TempDir,
    request: DeliveryRequest,
}

impl Harness {
    fn new(config: Value) -> Self {
        let home = tempfile::tempdir().unwrap();
        let root = home.path();
        let env = Environment::default();
        let paths = Paths::resolve(
            root.to_owned(),
            root.join("ai-reminder"),
            root.to_owned(),
            &env,
            false,
        );
        fs::create_dir_all(&paths.data_dir).unwrap();
        let mut channels = json!({"sound":{"enabled":false},"desktop":{"enabled":false},"webhook":{"enabled":false},
            "gotify":{"enabled":false},"telegram":{"enabled":false},"email":{"enabled":false}});
        if let Some(values) = config["channels"].as_object() {
            channels.as_object_mut().unwrap().extend(values.clone());
        }
        let mut config = config;
        config["version"] = json!(2);
        config["channels"] = channels;
        fs::write(paths.settings(), serde_json::to_vec(&config).unwrap()).unwrap();
        let request = DeliveryRequest {
            settings: Settings::load(&paths, &env),
            environment: env,
            state: Store::new(paths.state()),
            notification: Notification {
                event_id: "p4-test-id".into(),
                source: "claude".into(),
                session_id: "test".into(),
                session_title: String::new(),
                turn_id: Some("turn".into()),
                cwd: Some(root.to_owned()),
                origin: Origin::Cli,
                timestamp: now_ms(),
                kind: NotificationKind::Complete,
                task: Task {
                    title: "fixture task".into(),
                    output: "answer with **bold** and <tag>".into(),
                    duration_ms: Some(1000),
                    ..Task::default()
                },
            },
            force: false,
            skip_dedupe: false,
            native_bridge: false,
            desktop_sink: None,
        };
        Self {
            _home: home,
            request,
        }
    }
}

struct Mock(TcpListener);
impl Mock {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        Self(listener)
    }
    fn url(&self) -> String {
        format!("http://{}", self.0.local_addr().unwrap())
    }
    fn accept(&self, wait: Duration) -> Option<TcpStream> {
        let until = Instant::now() + wait;
        loop {
            match self.0.accept() {
                Ok((socket, _)) => {
                    socket.set_nonblocking(false).unwrap();
                    socket
                        .set_read_timeout(Some(Duration::from_secs(4)))
                        .unwrap();
                    return Some(socket);
                }
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < until =>
                {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return None,
                Err(error) => panic!("mock accept: {error}"),
            }
        }
    }
    fn post(&self) -> (TcpStream, String, Vec<String>, Value) {
        let mut socket = self
            .accept(Duration::from_secs(5))
            .expect("incoming request");
        let mut reader = BufReader::new(&mut socket);
        let mut first = String::new();
        reader.read_line(&mut first).unwrap();
        let mut headers = Vec::new();
        let mut length = 0;
        loop {
            let mut line = String::new();
            assert_ne!(reader.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = value.trim().parse().unwrap();
            }
            headers.push(line.trim().to_owned());
        }
        let mut bytes = vec![0; length];
        reader.read_exact(&mut bytes).unwrap();
        (
            socket,
            first,
            headers,
            serde_json::from_slice(&bytes).unwrap(),
        )
    }
}

fn answer(mut socket: TcpStream, status: &str, extra_headers: &str, body: &str) {
    write!(socket,"HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{extra_headers}Connection: close\r\n\r\n{body}", body.len()).unwrap();
}

#[test]
fn claude_hook_desktop_notice_leads_with_task_and_status() {
    let mut harness = Harness::new(json!({
        "ui":{"language":"zh-CN"}, "channels":{"desktop":{"enabled":true}}
    }));
    let note = &mut harness.request.notification;
    note.origin = Origin::Hook;
    note.cwd = Some(harness._home.path().join("demo-project"));
    note.task.title = "Claude 完成".into();
    note.task.output = "\n**已修复登录超时。**\r\n\n- 相关测试已通过，见 `login.rs`。".into();
    note.task.user_text = "修复登录超时".into();
    note.task.duration_ms = None;
    let (send, recv) = mpsc::channel();
    harness.request.desktop_sink = Some(Arc::new(move |notice| send.send(notice).is_ok()));

    let result = submit(harness.request).unwrap().wait().unwrap();
    assert!(result
        .results
        .iter()
        .any(|item| item.channel == "desktop" && item.ok));
    let notice = recv.try_recv().unwrap();
    assert_eq!(notice.title, "修复登录超时");
    assert_eq!(
        notice.body,
        "Claude 已完成\n结果：已修复登录超时。 相关测试已通过，见 login.rs。"
    );
}

#[test]
fn claude_session_title_forms_the_subtitle_line() {
    let mut harness = Harness::new(json!({
        "ui":{"language":"zh-CN"}, "channels":{"desktop":{"enabled":true}}
    }));
    let note = &mut harness.request.notification;
    note.origin = Origin::Hook;
    note.session_title = "登录超时排查".into();
    note.task.title = "Claude 完成".into();
    note.task.output = "已修复。".into();
    note.task.user_text = "修复登录超时".into();
    note.task.duration_ms = Some(90_000);
    let (send, recv) = mpsc::channel();
    harness.request.desktop_sink = Some(Arc::new(move |notice| send.send(notice).is_ok()));

    let result = submit(harness.request).unwrap().wait().unwrap();
    assert!(result
        .results
        .iter()
        .any(|item| item.channel == "desktop" && item.ok));
    let notice = recv.try_recv().unwrap();
    assert_eq!(notice.title, "修复登录超时");
    assert_eq!(
        notice.body,
        "登录超时排查 · Claude 已完成\n结果：已修复。\n耗时：1m 30s"
    );
}

#[test]
fn claude_session_title_is_used_when_task_prompt_is_missing() {
    let mut harness = Harness::new(json!({
        "ui":{"language":"zh-CN"}, "channels":{"desktop":{"enabled":true}}
    }));
    let note = &mut harness.request.notification;
    note.origin = Origin::Hook;
    note.session_title = "登录超时排查".into();
    note.task.title = "Claude 完成".into();
    note.task.output = "已修复。".into();
    note.task.user_text = String::new();
    note.task.duration_ms = None;
    let (send, recv) = mpsc::channel();
    harness.request.desktop_sink = Some(Arc::new(move |notice| send.send(notice).is_ok()));

    let result = submit(harness.request).unwrap().wait().unwrap();
    assert!(result
        .results
        .iter()
        .any(|item| item.channel == "desktop" && item.ok));
    let notice = recv.try_recv().unwrap();
    assert_eq!(notice.title, "登录超时排查");
    assert_eq!(notice.body, "Claude 已完成\n结果：已修复。");
}

#[test]
fn claude_watch_desktop_notice_bounds_unicode_and_omits_missing_context() {
    let mut harness = Harness::new(json!({
        "ui":{"language":"en"}, "channels":{"desktop":{"enabled":true}}
    }));
    let note = &mut harness.request.notification;
    note.origin = Origin::Watch;
    note.cwd = None;
    note.task.title = "Claude 完成".into();
    note.task.output = "🚀 ".repeat(120);
    note.task.user_text = " \r\n\t\0".into();
    let (send, recv) = mpsc::channel();
    harness.request.desktop_sink = Some(Arc::new(move |notice| send.send(notice).is_ok()));

    let result = submit(harness.request).unwrap().wait().unwrap();
    assert!(result
        .results
        .iter()
        .any(|item| item.channel == "desktop" && item.ok));
    let notice = recv.try_recv().unwrap();
    assert_eq!(notice.title, "Claude completed");
    let (result, duration) = notice.body.split_once('\n').unwrap();
    let preview = result.strip_prefix("Result: ").unwrap();
    assert!(preview.starts_with("🚀 🚀") && preview.ends_with('…'));
    assert!(preview.encode_utf16().count() <= 120);
    assert_eq!(duration, "Duration: 1s");
}

#[test]
fn source_urls_retry_in_order_and_partial_success_does_not_repeat_successful_destination() {
    let mock = Mock::new();
    let origin = mock.url();
    let mut sandbox = Harness::new(json!({
        "channels":{"webhook":{"enabled":true,"urls":[format!("{origin}/ignored")]}},
        "sources":{"claude":{"webhookUrls":[format!("{origin}/one?token=fake-secret"),format!("{origin}/two?token=other-secret")]}}
    }));
    sandbox.request.environment =
        Environment::new([("WEBHOOK_URLS".into(), format!("{origin}/global"))]);
    let pending = submit(sandbox.request.clone()).unwrap();
    let mut idempotency = None;
    for (status, body) in [
        ("429 Too Many Requests", "{}"),
        ("503 Service Unavailable", "{}"),
        ("200 OK", r#"{"ok":true}"#),
    ] {
        let (socket, path, headers, payload) = mock.post();
        assert!(path.starts_with("POST /one?token=fake-secret "));
        assert_eq!(payload["msg_type"], "post");
        let key = headers
            .into_iter()
            .find(|line| line.to_ascii_lowercase().starts_with("idempotency-key:"))
            .unwrap();
        assert_eq!(idempotency.get_or_insert(key.clone()), &key);
        answer(socket, status, "Retry-After: 0\r\n", body);
    }
    let (socket, path, _, _) = mock.post();
    assert!(path.starts_with("POST /two?token=other-secret "));
    answer(
        socket,
        "200 OK",
        "",
        r#"{"code":403,"msg":"secret=https://fake.invalid/one?token=other-secret"}"#,
    );
    let report = pending.wait().unwrap();
    let webhook = &report.results[0];
    assert!(!webhook.ok);
    assert_eq!(webhook.destinations[0].attempts, 3);
    assert_eq!(webhook.destinations[0].stage, Stage::Confirmed);
    assert_eq!(webhook.destinations[1].stage, Stage::Rejected);
    assert_eq!(webhook.destinations[1].attempts, 1);
    let json = serde_json::to_string(&report).unwrap();
    assert!(
        !json.contains("other-secret")
            && !json.contains("fake-secret")
            && !json.contains("https://")
    );
    assert!(submit(sandbox.request).unwrap().wait().unwrap().skipped);
    assert!(mock.accept(Duration::from_millis(100)).is_none());
}

#[test]
fn ambiguous_timeout_is_not_retried_and_connection_refusal_can_reenter() {
    let mock = Mock::new();
    let sandbox = Harness::new(
        json!({"channels":{"webhook":{"enabled":true,"urls":[mock.url()],"timeoutMs":150}}}),
    );
    let pending = submit(sandbox.request.clone()).unwrap();
    let (socket, _, _, _) = mock.post();
    let report = pending.wait().unwrap();
    let target = &report.results[0].destinations[0];
    assert_eq!(target.attempts, 1);
    assert_eq!(target.stage, Stage::Unknown);
    assert_eq!(target.error.as_deref(), Some("timeout"));
    drop(socket);
    assert!(submit(sandbox.request).unwrap().wait().unwrap().skipped);
    assert!(mock.accept(Duration::from_millis(100)).is_none());

    let unused = Mock::new();
    let endpoint = unused.url();
    drop(unused);
    let refused = Harness::new(
        json!({"channels":{"webhook":{"enabled":true,"urls":[endpoint],"timeoutMs":2000}}}),
    );
    for _ in 0..2 {
        let report = submit(refused.request.clone()).unwrap().wait().unwrap();
        assert!(!report.skipped);
        assert_eq!(report.results[0].destinations[0].stage, Stage::NotSent);
    }
}

#[test]
fn webhook_and_gotify_start_together_without_waiting_for_summary() {
    let channels = Mock::new();
    let model = Mock::new();
    let sandbox = Harness::new(json!({"channels":{
        "webhook":{"enabled":true,"urls":[format!("{}/hook",channels.url())]},
        "gotify":{"enabled":true,"url":channels.url(),"appToken":"mock-token"}
    },"sources":{"claude":{"channels":{"gotify":true}}},
    "summary":{"enabled":true,"apiUrl":model.url(),"apiKey":"mock-key","timeoutMs":4000}}));
    let pending = submit(sandbox.request).unwrap();
    let (blocked_model, route, _, _) = model.post();
    assert!(route.starts_with("POST /v1/chat/completions "));
    let first = channels.post();
    let second = channels.post();
    let paths = [first.1.as_str(), second.1.as_str()];
    assert!(paths
        .iter()
        .any(|path| path.starts_with("POST /message?token=mock-token ")));
    assert!(paths.iter().any(|path| path.starts_with("POST /hook ")));
    let post = if first.1.starts_with("POST /hook ") {
        &first.3
    } else {
        &second.3
    };
    assert!(post.to_string().contains("answer with **bold**"));
    answer(first.0, "200 OK", "", "{}");
    answer(second.0, "200 OK", "", "{}");
    let report = pending.wait().unwrap();
    assert_eq!(report.results.len(), 2);
    assert!(report.results.iter().all(|item| item.ok));
    assert_eq!(report.summary.unwrap()["reason"], "deliveryBudget");
    drop(blocked_model);
}

#[test]
fn telegram_renders_html_falls_back_once_and_redacts_authentication_rejection() {
    let mock = Mock::new();
    let sandbox = Harness::new(json!({"channels":{"telegram":{
        "enabled":true,"botToken":"123:fake-token","chatId":"fixture-chat","apiUrl":mock.url()
    }},"sources":{"claude":{"channels":{"telegram":true}}}}));
    let pending = submit(sandbox.request.clone()).unwrap();
    let (socket, path, _, html) = mock.post();
    assert!(path.starts_with("POST /bot123:fake-token/sendMessage "));
    assert_eq!(html["parse_mode"], "HTML");
    assert!(html["text"]
        .as_str()
        .unwrap()
        .contains("<b>bold</b> and &lt;tag&gt;"));
    answer(
        socket,
        "400 Bad Request",
        "",
        r#"{"ok":false,"error_code":400,"description":"Bad Request: can't parse entities"}"#,
    );
    let (socket, _, _, plain) = mock.post();
    assert!(plain.get("parse_mode").is_none());
    assert!(plain["text"]
        .as_str()
        .unwrap()
        .contains("**bold** and <tag>"));
    answer(
        socket,
        "200 OK",
        "",
        r#"{"ok":true,"result":{"message_id":42}}"#,
    );
    let result = pending.wait().unwrap();
    assert_eq!(result.results[0].message_id.as_deref(), Some("42"));

    std::thread::scope(|workers| {
        let run = workers
            .spawn(|| telegram_check(&sandbox.request.settings, &sandbox.request.environment));
        let (socket, path, _, _) = mock.post();
        assert!(path.contains("/getMe "));
        answer(
            socket,
            "401 Unauthorized",
            "",
            r#"{"ok":false,"error_code":401,"description":"https://example.invalid/bot123:fake-token"}"#,
        );
        let value = run.join().unwrap();
        assert_eq!(value["ok"], false);
        assert_eq!(value["stage"], "getMe");
        assert!(!value.to_string().contains("fake-token"));
        assert!(!value.to_string().contains("example.invalid"));
    });
}

#[test]
fn telegram_uses_connect_over_http_and_tls_before_a_secure_proxy() {
    for secure in [false, true] {
        let mock = Mock::new();
        let proxy = format!(
            "{}://fixture-user:fixture-pass@{}",
            if secure { "https" } else { "http" },
            mock.0.local_addr().unwrap()
        );
        let sandbox = Harness::new(json!({"channels":{"telegram":{
            "enabled":true,"botToken":"123:fixture-token","chatId":"fixture-chat",
            "proxyUrl":proxy,"timeoutMs":1000
        }}}));
        std::thread::scope(|workers| {
            let pending = workers
                .spawn(|| telegram_check(&sandbox.request.settings, &sandbox.request.environment));
            let mut sock = mock.accept(Duration::from_secs(3)).unwrap();
            if secure {
                let mut tls = [0u8; 5];
                sock.read_exact(&mut tls).unwrap();
                assert_eq!(
                    &tls[..2],
                    &[22, 3],
                    "secure proxy must receive a TLS ClientHello first"
                );
            } else {
                let mut reader = BufReader::new(&mut sock);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert!(line.starts_with("CONNECT api.telegram.org:443 "));
                let mut authenticated = false;
                loop {
                    line.clear();
                    assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                    authenticated |= line
                        .to_ascii_lowercase()
                        .starts_with("proxy-authorization: basic ");
                    assert!(!line.contains("fixture-token"));
                }
                assert!(authenticated);
                answer(sock, "407 Proxy Authentication Required", "", "{}");
                let result = pending.join().unwrap();
                assert_eq!(result["ok"], false);
                assert_eq!(result["proxyEnabled"], true);
                assert!(!result.to_string().contains("fixture-pass"));
                return;
            }
            drop(sock);
            let result = pending.join().unwrap();
            assert_eq!(result["ok"], false);
            assert_eq!(result["proxyEnabled"], true);
            assert!(!result.to_string().contains("fixture-pass"));
        });
    }
}

#[test]
fn smtp_auth_recipients_and_message_id_are_preserved() {
    let mock = Mock::new();
    let sandbox = Harness::new(json!({"channels":{"email":{
        "enabled":true,"host":"127.0.0.1","port":mock.0.local_addr().unwrap().port(),
        "secure":false,"user":"sender@example.invalid","pass":"fixture-pass",
        "to":"one@example.invalid,two@example.invalid"
    }},"sources":{"claude":{"channels":{"email":true}}}}));
    let pending = submit(sandbox.request).unwrap();
    let mut socket = mock.accept(Duration::from_secs(5)).unwrap();
    let mut input = BufReader::new(socket.try_clone().unwrap());
    socket.write_all(b"220 localhost ESMTP\r\n").unwrap();
    let mut recipients = 0;
    let mut authenticated = false;
    let mut message = String::new();
    loop {
        let mut line = String::new();
        if input.read_line(&mut line).unwrap() == 0 {
            break;
        }
        let reply = if line.starts_with("EHLO") {
            "250-localhost\r\n250 AUTH PLAIN\r\n"
        } else if line.starts_with("AUTH PLAIN") {
            authenticated = true;
            "235 Authentication successful\r\n"
        } else if line.starts_with("MAIL FROM:") {
            "250 OK\r\n"
        } else if line.starts_with("RCPT TO:") {
            recipients += 1;
            "250 OK\r\n"
        } else if line.starts_with("DATA") {
            socket.write_all(b"354 Enter message\r\n").unwrap();
            loop {
                let mut body = String::new();
                assert_ne!(input.read_line(&mut body).unwrap(), 0);
                if body == ".\r\n" {
                    break;
                }
                message.push_str(&body);
            }
            "250 message accepted\r\n"
        } else if line.starts_with("QUIT") {
            socket.write_all(b"221 Bye\r\n").unwrap();
            break;
        } else {
            panic!("unexpected SMTP verb");
        };
        socket.write_all(reply.as_bytes()).unwrap();
    }
    let result = pending.wait().unwrap();
    assert!(authenticated);
    assert_eq!(recipients, 2);
    let outcome = &result.results[0];
    assert_eq!(outcome.stage, Stage::Confirmed);
    assert!(message.contains("fixture task"));
    assert!(message.contains(outcome.message_id.as_deref().unwrap()));
}

#[test]
fn smtp_requires_starttls_before_sending_credentials_when_configured() {
    let mock = Mock::new();
    let sandbox = Harness::new(json!({"channels":{"email":{
        "enabled":true,"host":"127.0.0.1","port":mock.0.local_addr().unwrap().port(),
        "secure":false,"startTls":"required","user":"sender@example.invalid",
        "pass":"should-not-cross-plaintext","to":"dest@example.invalid"
    }},"sources":{"claude":{"channels":{"email":true}}}}));
    let pending = submit(sandbox.request).unwrap();
    let mut socket = mock.accept(Duration::from_secs(5)).unwrap();
    let mut reader = BufReader::new(socket.try_clone().unwrap());
    socket.write_all(b"220 localhost ESMTP\r\n").unwrap();
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert!(line.starts_with("EHLO"));
    socket
        .write_all(b"250-localhost\r\n250-STARTTLS\r\n250 AUTH PLAIN\r\n")
        .unwrap();
    line.clear();
    reader.read_line(&mut line).unwrap();
    assert_eq!(line, "STARTTLS\r\n");
    socket.write_all(b"454 TLS unavailable\r\n").unwrap();
    line.clear();
    reader.read_line(&mut line).unwrap();
    assert!(!line.starts_with("AUTH"));
    if line.starts_with("QUIT") {
        socket.write_all(b"221 Bye\r\n").unwrap();
    }
    let report = pending.wait().unwrap();
    assert!(!report.results[0].ok);
    assert!(!serde_json::to_string(&report)
        .unwrap()
        .contains("should-not-cross-plaintext"));
}

#[test]
fn opt_in_summary_budget_preserves_original_body_and_safe_diagnostic_on_failure() {
    let webhook = Mock::new();
    let model = Mock::new();
    let sandbox = Harness::new(json!({
        "channels":{"webhook":{"enabled":true,"urls":[webhook.url()]}},
        "summary":{"enabled":true,"apiUrl":model.url(),"apiKey":"should-not-leak",
            "deliveryBudgetMs":2000,"timeoutMs":5000}
    }));
    let pending = submit(sandbox.request).unwrap();
    let (first, _, _, _) = model.post();
    answer(
        first,
        "403 Forbidden",
        "",
        r#"{"error":"https://model.example.invalid/key=should-not-leak"}"#,
    );
    let (delivery, _, _, body) = webhook.post();
    assert!(body.to_string().contains("answer with **bold**"));
    assert!(body.to_string().contains("HTTP 请求失败 HTTP 403"));
    assert!(!body.to_string().contains("should-not-leak"));
    answer(delivery, "200 OK", "", "{}");
    let report = pending.wait().unwrap();
    let diagnostic = report.summary.unwrap();
    assert_eq!(diagnostic["status"], 403);
    assert_eq!(diagnostic["error"], "http_error");
    assert!(!diagnostic.to_string().contains("model.example.invalid"));
}
