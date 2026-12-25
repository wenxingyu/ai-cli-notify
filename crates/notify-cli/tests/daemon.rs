use notify_daemon::Job;
use notify_ipc::{call, read_frame, write_frame, Client, Request, Response, Stream};
use notify_types::{now_ms, Event, EventKind, Origin, Task};
use serde_json::{json, Value};
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

const EXE: &str = env!("CARGO_BIN_EXE_ai-reminder");
const TIMEOUT: Duration = Duration::from_secs(5);

struct Sandbox {
    root: tempfile::TempDir,
}

impl Sandbox {
    fn new(webhook: Option<&str>) -> Self {
        let root = tempfile::Builder::new()
            .prefix("p5 notify 测试 ")
            .tempdir()
            .unwrap();
        fs::write(
            root.path().join("settings.json"),
            serde_json::to_vec(&settings(webhook, true)).unwrap(),
        )
        .unwrap();
        Self { root }
    }
    fn root(&self) -> &Path {
        self.root.path()
    }
    fn endpoint(&self) -> PathBuf {
        notify_ipc::endpoint(self.root()).unwrap()
    }
    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(EXE);
        cmd.env_clear().envs([
            ("HOME", self.root().as_os_str()),
            ("USERPROFILE", self.root().as_os_str()),
            ("AI_CLI_COMPLETE_NOTIFY_DATA_DIR", self.root().as_os_str()),
        ]);
        for key in [
            "SYSTEMROOT",
            "WINDIR",
            "PATH",
            "COMSPEC",
            "TEMP",
            "TMP",
            "TMPDIR",
        ] {
            if let Some(value) = std::env::var_os(key) {
                cmd.env(key, value);
            }
        }
        cmd.current_dir(self.root()).args(args);
        cmd
    }
    fn cli(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }
    fn spawn(&self) -> OwnedChild {
        let child = self
            .command(&["daemon", "serve"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let child = OwnedChild(child);
        until(|| {
            self.try_call("GetStatus", Value::Null)
                .ok()
                .filter(|reply| reply.success)
        });
        child
    }
    fn try_call(&self, command: &str, payload: Value) -> std::io::Result<Response> {
        call(
            &self.endpoint(),
            &Request::new("test-client", command, payload),
            Duration::from_millis(300),
        )
    }
    fn rpc(&self, command: &str, payload: Value) -> Value {
        let reply = call(
            &self.endpoint(),
            &Request::new("test-client", command, payload),
            TIMEOUT,
        )
        .unwrap();
        assert!(reply.success, "{reply:?}");
        reply.payload
    }
    fn receipt(&self, id: &str) -> Value {
        self.rpc("GetStatus", json!({"event_id":id}))["receipt"].clone()
    }
    fn hook(&self, transcript: &Path, answer: &str) -> Child {
        let mut child = self
            .command(&["notify", "--source", "gemini", "--from-hook"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let input = json!({"hook_event_name":"AfterAgent","transcript_path":transcript,"prompt_response":answer});
        child
            .stdin
            .take()
            .unwrap()
            .write_all(&serde_json::to_vec(&input).unwrap())
            .unwrap();
        child
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = self.try_call("Shutdown", Value::Null);
    }
}

struct OwnedChild(Child);
impl Drop for OwnedChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn until<T>(mut observe: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(value) = observe() {
            return value;
        }
        assert!(Instant::now() < end, "condition timed out");
        thread::sleep(Duration::from_millis(15));
    }
}

fn json_stdout(out: Output) -> Value {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

fn settings(webhook: Option<&str>, fallback: bool) -> Value {
    json!({"version":2,"daemon":{"standaloneFallback":fallback}, "channels":{
        "webhook":{"enabled":webhook.is_some(),"urls":webhook.into_iter().collect::<Vec<_>>()},
        "sound":{"enabled":false},"desktop":{"enabled":false},"email":{"enabled":false},"telegram":{"enabled":false},"gotify":{"enabled":false}
    }})
}

fn job(id: String, title: &str, delay: u64) -> Job {
    let mut event = Event::new(
        "gemini",
        &id,
        Origin::Hook,
        EventKind::TaskCompleted(Task {
            title: title.into(),
            ..Task::default()
        }),
    );
    event.event_id = id;
    Job::new(event, false, false, delay)
}

fn request(job: &Job) -> Request {
    Request::new(
        &job.event.event_id,
        "Notify",
        serde_json::to_value(job).unwrap(),
    )
}

fn submit(client: &mut Client, request: &Request) -> Response {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let reply = client.request(request, deadline).unwrap();
        if !reply.error.as_ref().is_some_and(|error| error.retryable) {
            return reply;
        }
        assert!(Instant::now() < deadline, "{reply:?}");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn native_ipc_concurrent_1000_events_and_idempotent_replay() {
    let sandbox = Sandbox::new(None);
    let _daemon = sandbox.spawn();
    let endpoint = sandbox.endpoint();
    thread::scope(|scope| {
        for shard in 0..4 {
            let endpoint = &endpoint;
            scope.spawn(move || {
                let mut client = Client::connect(endpoint, Instant::now() + TIMEOUT).unwrap();
                for index in 0..250 {
                    let job = job(format!("bulk-{shard}-{index}"), "load", 0);
                    let reply = submit(&mut client, &request(&job));
                    assert!(reply.success, "{reply:?}");
                    assert_eq!(reply.payload["persisted"], true);
                    assert_eq!(reply.payload["status"], "accepted");
                }
            });
        }
    });
    until(|| (sandbox.rpc("GetStatus", Value::Null)["pending"] == 0).then_some(()));
    for shard in 0..4 {
        assert_eq!(
            sandbox.receipt(&format!("bulk-{shard}-249"))["status"],
            "processed"
        );
    }
    let mut event = job("stable-id".into(), "same content", 0);
    let initial = call(&endpoint, &request(&event), TIMEOUT).unwrap();
    assert_eq!(initial.payload["status"], "accepted");
    let duplicate = call(&endpoint, &request(&event), TIMEOUT).unwrap();
    assert_eq!(duplicate.payload["status"], "duplicate");
    event.event.timestamp += 1;
    let conflict = call(&endpoint, &request(&event), TIMEOUT)
        .unwrap()
        .error
        .unwrap();
    assert_eq!(conflict.code, "CONFLICT");
}

#[test]
fn daemon_negotiates_and_recovers_from_abandoned_and_oversized_frames() {
    let sandbox = Sandbox::new(None);
    let _daemon = sandbox.spawn();
    let endpoint = sandbox.endpoint();
    let mut stream = Stream::connect(&endpoint, Instant::now() + TIMEOUT).unwrap();
    write_frame(
        &mut stream,
        &Request::new("early", "GetStatus", Value::Null),
    )
    .unwrap();
    assert_eq!(
        read_frame::<Response>(&mut stream)
            .unwrap()
            .error
            .unwrap()
            .code,
        "HANDSHAKE_REQUIRED"
    );
    let mut bad_version = Request::new("version", "Hello", Value::Null);
    bad_version.protocol_version.major = 2;
    write_frame(&mut stream, &bad_version).unwrap();
    assert_eq!(
        read_frame::<Response>(&mut stream)
            .unwrap()
            .error
            .unwrap()
            .code,
        "VERSION_MISMATCH"
    );
    write_frame(&mut stream, &Request::new("hello", "Hello", Value::Null)).unwrap();
    assert!(read_frame::<Response>(&mut stream).unwrap().success);
    write_frame(
        &mut stream,
        &Request::new("unknown", "OpenArbitraryCommand", Value::Null),
    )
    .unwrap();
    assert_eq!(
        read_frame::<Response>(&mut stream)
            .unwrap()
            .error
            .unwrap()
            .code,
        "UNKNOWN_COMMAND"
    );
    write_frame(
        &mut stream,
        &request(&job("ignored-ack".into(), "recover", 0)),
    )
    .unwrap();
    // The peer closes while a reply is still in flight.
    drop(stream);
    let event = job("explicit-replay".into(), "recover", 0);
    let mut stream = Stream::connect(&endpoint, Instant::now() + TIMEOUT).unwrap();
    write_frame(&mut stream, &Request::new("hello", "Hello", Value::Null)).unwrap();
    assert!(read_frame::<Response>(&mut stream).unwrap().success);
    write_frame(&mut stream, &request(&event)).unwrap();
    until(|| (sandbox.receipt("explicit-replay")["status"] != "unknown").then_some(()));
    drop(stream);
    let reply = call(&endpoint, &request(&event), TIMEOUT).unwrap();
    assert_eq!(reply.payload["status"], "duplicate");
    let mut legacy = Stream::connect(&endpoint, Instant::now() + TIMEOUT).unwrap();
    write_frame(
        &mut legacy,
        &json!({"requestId":"hello","method":"hello","params":{"major":1,"minor":0}}),
    )
    .unwrap();
    assert_eq!(read_frame::<Value>(&mut legacy).unwrap()["ok"], true);
    let source = json!({"source":"codex","origin":"hook","kind":"completed","sessionId":"legacy",
        "turnId":"turn","parentSessionId":null,"cwd":null,"observedAt":42,"durationMs":null,
        "output":"p2 event","userText":"","task":null,"dedupeKey":null,"skipSummary":false,"delayMs":0});
    let ingest = json!({"requestId":"event","method":"event.ingest","params":{"event":source}});
    for status in ["accepted", "duplicate"] {
        write_frame(&mut legacy, &ingest).unwrap();
        assert_eq!(
            read_frame::<Value>(&mut legacy).unwrap()["result"]["status"],
            status
        );
    }
    let mut oversized = Stream::connect(&endpoint, Instant::now() + TIMEOUT).unwrap();
    oversized
        .write_all(&((notify_ipc::MAX_FRAME + 1) as u32).to_be_bytes())
        .unwrap();
    assert!(oversized.read(&mut [0]).map_or(true, |n| n == 0));
    assert_eq!(sandbox.rpc("GetStatus", Value::Null)["running"], true);
}

#[test]
fn killed_daemon_restores_acknowledged_unprocessed_event() {
    let (server, url) = server();
    let sandbox = Sandbox::new(Some(&url));
    let mut daemon = sandbox.spawn();
    let event = job("restart-job".into(), "persisted restart marker", 2200);
    let reply = call(&sandbox.endpoint(), &request(&event), TIMEOUT).unwrap();
    assert_eq!(reply.payload["status"], "accepted");
    assert_eq!(sandbox.receipt("restart-job")["status"], "persisted");
    daemon.0.kill().unwrap();
    assert!(!daemon.0.wait().unwrap().success());
    let _daemon = sandbox.spawn();
    let (socket, body) = post(&server);
    assert!(body.contains("persisted restart marker"));
    respond(socket);
    let receipt = until(|| {
        let receipt = sandbox.receipt("restart-job");
        (receipt["status"] == "processed").then_some(receipt)
    });
    assert_eq!(receipt["delivery"]["results"][0]["ok"], true);
    let duplicate = call(&sandbox.endpoint(), &request(&event), TIMEOUT).unwrap();
    assert_eq!(duplicate.payload["status"], "duplicate");
    assert_eq!(
        server.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn hooks_ack_before_network_and_fall_back_or_persist_when_daemon_absent() {
    let (server, url) = server();
    let sandbox = Sandbox::new(Some(&url));
    let mut daemon = sandbox.spawn();
    let transcript = sandbox.root().join("gemini.json");
    fs::write(
        &transcript,
        r#"{"sessionId":"gemini-p5","messages":[{"type":"user","content":"test"}]}"#,
    )
    .unwrap();
    let mut hook = sandbox.hook(&transcript, "ack before network");
    let (socket, body) = post(&server);
    assert!(body.contains("ack before network"));
    assert!(until(|| hook.try_wait().unwrap()).success());
    let output = hook.wait_with_output().unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "{}");
    respond(socket);
    until(|| (sandbox.rpc("GetStatus", Value::Null)["pending"] == 0).then_some(()));
    sandbox.rpc("Shutdown", Value::Null);
    assert!(daemon.0.wait().unwrap().success());

    let mut fallback = sandbox.hook(&transcript, "standalone delivery");
    let (socket, body) = post(&server);
    assert!(body.contains("standalone delivery"));
    assert!(fallback.try_wait().unwrap().is_none());
    respond(socket);
    assert!(fallback.wait_with_output().unwrap().status.success());

    fs::write(
        sandbox.root().join("settings.json"),
        serde_json::to_vec(&settings(Some(&url), false)).unwrap(),
    )
    .unwrap();
    let queued = sandbox
        .hook(&transcript, "offline persisted with fallback off")
        .wait_with_output()
        .unwrap();
    assert!(
        queued.status.success(),
        "{}",
        String::from_utf8_lossy(&queued.stderr)
    );
    assert_eq!(
        server.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    let _daemon = sandbox.spawn();
    let (socket, body) = post(&server);
    assert!(body.contains("offline persisted with fallback off"));
    respond(socket);
}

#[test]
fn timed_out_hook_fallback_keeps_the_same_durable_event_id() {
    let (server, url) = server();
    let sandbox = Sandbox::new(Some(&url));
    let event = job(
        "same-after-timeout".into(),
        "fallback after lost receipt",
        0,
    );
    let endpoint = sandbox.endpoint();
    let (ready, bound) = std::sync::mpsc::sync_channel(1);
    let peer_endpoint = endpoint.clone();
    let peer = thread::spawn(move || {
        let mut listener = notify_ipc::Listener::bind(&peer_endpoint).unwrap();
        ready.send(()).unwrap();
        let mut connection = until(|| listener.accept(Duration::from_millis(50)).unwrap());
        connection.set_deadline(Instant::now() + TIMEOUT);
        let hello = read_frame::<Request>(&mut connection).unwrap();
        write_frame(
            &mut connection,
            &Response::new(hello.request_id, Ok(Value::Null)),
        )
        .unwrap();
        let notify = read_frame::<Request>(&mut connection).unwrap();
        assert_eq!(notify.payload["event"]["event_id"], "same-after-timeout");
        // Keep the socket open past the hook deadline without returning an ACK.
        thread::sleep(notify_ipc::HOOK_TIMEOUT + Duration::from_millis(150));
    });
    bound.recv_timeout(TIMEOUT).unwrap();
    let paths = notify_config::Paths::resolve(
        sandbox.root().into(),
        EXE.into(),
        sandbox.root().into(),
        &notify_config::Environment::default(),
        cfg!(target_os = "macos"),
    );
    let profile = notify_daemon::Profile::new(
        notify_config::Paths {
            data_dir: sandbox.root().into(),
            ..paths
        },
        notify_config::Environment::default(),
    );
    thread::scope(|scope| {
        let local = scope.spawn(|| notify_daemon::send_hook(&profile, &endpoint, &event).unwrap());
        let (socket, body) = post(&server);
        assert!(body.contains("fallback after lost receipt"));
        respond(socket);
        let notify_daemon::HookDispatch::Receipt(receipt) = local.join().unwrap() else {
            panic!("expected durable fallback receipt");
        };
        assert_eq!(receipt["persisted"], true);
        assert_eq!(receipt["delivery"]["results"][0]["ok"], true);
    });
    peer.join().unwrap();
    let _daemon = sandbox.spawn();
    let duplicate = call(&sandbox.endpoint(), &request(&event), TIMEOUT).unwrap();
    assert_eq!(duplicate.payload["status"], "duplicate");
    assert_eq!(
        server.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn daemon_watch_and_hook_share_the_same_delivery_claim() {
    let (server, url) = server();
    let sandbox = Sandbox::new(Some(&url));
    let file = sandbox
        .root()
        .join(".gemini/tmp/project/chats/session-p5.json");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(
        &file,
        br#"{"messages":[{"type":"user","timestamp":"2024-01-01T00:00:00Z","content":"task"}]}"#,
    )
    .unwrap();
    let _daemon = sandbox.spawn();
    sandbox.rpc(
        "RegisterSession",
        json!({"session_id":"watcher","watch":{"sources":["gemini"],"gemini_quiet_ms":500}}),
    );
    let contains_log = |needle: &str| {
        fs::read_dir(sandbox.root().join("watch-logs"))
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .any(|entry| fs::read_to_string(entry.path()).is_ok_and(|log| log.contains(needle)))
    };
    until(|| contains_log("[watch][gemini] following").then_some(()));
    let hook = sandbox.hook(&file, "hook watch shared answer");
    let (socket, body) = post(&server);
    assert!(body.contains("hook watch shared answer"));
    respond(socket);
    assert!(hook.wait_with_output().unwrap().status.success());
    fs::write(&file, br#"{"messages":[{"type":"user","timestamp":"2024-01-01T00:00:00Z","content":"task"},{"type":"gemini","timestamp":"2024-01-01T00:00:01Z","content":"hook watch shared answer"}]}"#).unwrap();
    until(|| contains_log("duplicate notification suppressed").then_some(()));
    assert_eq!(
        server.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn daemon_cli_lifecycle_and_watch_leases_share_one_native_backend() {
    let sandbox = Sandbox::new(None);
    assert_eq!(
        json_stdout(sandbox.cli(&["daemon", "status"]))["running"],
        false
    );
    assert_eq!(sandbox.cli(&["daemon", "health"]).status.code(), Some(1));
    let first = json_stdout(sandbox.cli(&["daemon", "start"]));
    assert_eq!(
        json_stdout(sandbox.cli(&["daemon", "start"]))["pid"],
        first["pid"]
    );
    assert_eq!(
        json_stdout(sandbox.cli(&["daemon", "health"]))["healthy"],
        true
    );
    let watch = json!({"sources":["gemini"]});
    for id in ["session-a", "session-b"] {
        sandbox.rpc(
            "RegisterSession",
            json!({"session_id":id,"lease_ms":6000,"watch":watch}),
        );
    }
    let state = until(|| {
        let state = sandbox.rpc("WatchStatus", Value::Null);
        (state["native_online"] == true).then_some(state)
    });
    assert_eq!(state["registrations"], 2);
    assert_eq!(state["roots"], 1);
    assert_eq!(state["sources"], json!(["gemini"]));
    assert_eq!(
        sandbox.rpc("UnregisterSession", json!({"session_id":"session-a"}))["removed"],
        true
    );
    assert_eq!(sandbox.rpc("WatchStatus", Value::Null)["roots"], 1);
    sandbox.rpc(
        "RegisterSession",
        json!({"session_id":"session-b","lease_ms":1000,"watch":watch}),
    );
    until(|| (sandbox.rpc("WatchStatus", Value::Null)["active"] == false).then_some(()));
    fs::write(sandbox.root().join("settings.json"), b"{").unwrap();
    assert_eq!(
        sandbox
            .try_call("ReloadConfig", Value::Null)
            .unwrap()
            .error
            .unwrap()
            .code,
        "INVALID_REQUEST"
    );
    let mut config = settings(None, true);
    config["daemon"]["watchSources"] = "gemini".into();
    fs::write(
        sandbox.root().join("settings.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
    assert_eq!(
        json_stdout(sandbox.cli(&["daemon", "reload-config"]))["config_revision"],
        1
    );
    until(|| (sandbox.rpc("WatchStatus", Value::Null)["active"] == true).then_some(()));
    let receipt =
        json_stdout(sandbox.cli(&["daemon", "test-notification", "--title", "local test"]));
    let id = receipt["event_id"].as_str().unwrap();
    assert_eq!(receipt["persisted"], true);
    until(|| (sandbox.receipt(id)["status"] == "processed").then_some(()));
    let next = json_stdout(sandbox.cli(&["daemon", "restart"]));
    assert_ne!(next["pid"], first["pid"]);
    until(|| (sandbox.rpc("WatchStatus", Value::Null)["active"] == true).then_some(()));
    assert_eq!(
        json_stdout(sandbox.cli(&["daemon", "stop"]))["running"],
        false
    );
}

fn server() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/webhook", listener.local_addr().unwrap());
    (listener, url)
}

fn post(listener: &TcpListener) -> (TcpStream, String) {
    let mut stream = until(|| listener.accept().ok().map(|(stream, _)| stream));
    stream.set_nonblocking(false).unwrap();
    stream.set_read_timeout(Some(TIMEOUT)).unwrap();
    let mut bytes = Vec::new();
    let (header, length) = loop {
        let mut data = [0; 4096];
        let read = stream.read(&mut data).unwrap();
        assert_ne!(read, 0);
        bytes.extend_from_slice(&data[..read]);
        if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
            let header = String::from_utf8_lossy(&bytes[..end]);
            let length = header
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().unwrap())
                })
                .unwrap();
            break (end + 4, length);
        }
    };
    if bytes.len() < header + length {
        let mut rest = vec![0; header + length - bytes.len()];
        stream.read_exact(&mut rest).unwrap();
        bytes.extend(rest);
    }
    (
        stream,
        String::from_utf8_lossy(&bytes[header..header + length]).into_owned(),
    )
}

fn respond(mut stream: TcpStream) {
    stream
        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
        .unwrap();
}

fn stats(mut durations: Vec<f64>) -> Value {
    durations.sort_by(f64::total_cmp);
    let at = |percent: usize| durations[(durations.len() * percent).div_ceil(100) - 1];
    json!({"n":durations.len(),"p50_ms":at(50),"p95_ms":at(95),"p99_ms":at(99),"max_ms":at(100)})
}

#[test]
#[ignore = "run explicitly with --release to collect performance baselines"]
fn daemon_release_benchmark() {
    let sandbox = Sandbox::new(None);
    let mut cold = vec![];
    for _ in 0..12 {
        let start = Instant::now();
        assert_eq!(
            json_stdout(sandbox.cli(&["daemon", "start"]))["running"],
            true
        );
        cold.push(start.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(
            json_stdout(sandbox.cli(&["daemon", "stop"]))["running"],
            false
        );
    }
    let pid = json_stdout(sandbox.cli(&["daemon", "start"]))["pid"]
        .as_u64()
        .unwrap();
    let endpoint = sandbox.endpoint();
    let mut fresh = vec![];
    let mut warm = vec![];
    let request = Request::new("bench", "GetStatus", Value::Null);
    for _ in 0..50 {
        let start = Instant::now();
        assert!(call(&endpoint, &request, TIMEOUT).unwrap().success);
        fresh.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    let mut client = Client::connect(&endpoint, Instant::now() + TIMEOUT).unwrap();
    for _ in 0..100 {
        let start = Instant::now();
        assert!(
            client
                .request(&request, Instant::now() + TIMEOUT)
                .unwrap()
                .success
        );
        warm.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    drop(client);
    let batch = Instant::now();
    let handles: Vec<_> = (0..4)
        .map(|shard| {
            let endpoint = endpoint.clone();
            thread::spawn(move || {
                let mut client = Client::connect(&endpoint, Instant::now() + TIMEOUT).unwrap();
                (0..250)
                    .map(|i| {
                        let job = job(format!("bench-{shard}-{i}"), "benchmark", 0);
                        let request = self::request(&job);
                        let start = Instant::now();
                        assert_eq!(submit(&mut client, &request).payload["persisted"], true);
                        start.elapsed().as_secs_f64() * 1000.0
                    })
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    let acknowledgements = handles
        .into_iter()
        .flat_map(|handle| handle.join().unwrap())
        .collect();
    let batch_ms = batch.elapsed().as_secs_f64() * 1000.0;
    until(|| (sandbox.rpc("GetStatus", Value::Null)["pending"] == 0).then_some(()));
    let drained_ms = batch.elapsed().as_secs_f64() * 1000.0;
    let idle = idle_stats(pid);
    println!(
        "{}",
        json!({"cold_process_to_status":stats(cold),"new_connection_status":stats(fresh),"connected_status":stats(warm),"durable_ack":stats(acknowledgements),"concurrent_1000_batch_ms":batch_ms,"drained_total_ms":drained_ms,"idle":idle,"measured_at_ms":now_ms()})
    );
    assert_eq!(
        json_stdout(sandbox.cli(&["daemon", "stop"]))["running"],
        false
    );
}

#[cfg(windows)]
fn idle_stats(pid: u64) -> Value {
    let command = format!("$p = Get-Process -Id {pid}; $a = $p.TotalProcessorTime.TotalMilliseconds; $t = [Diagnostics.Stopwatch]::StartNew(); Start-Sleep -Seconds 10; $p.Refresh(); @{{window_ms=$t.ElapsedMilliseconds; cpu_ms=($p.TotalProcessorTime.TotalMilliseconds-$a); working_set_bytes=$p.WorkingSet64; private_bytes=$p.PrivateMemorySize64}} | ConvertTo-Json -Compress");
    let output = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &command])
        .output()
        .unwrap();
    json_stdout(output)
}

#[cfg(not(windows))]
fn idle_stats(_: u64) -> Value {
    Value::Null
}

#[test]
fn daemon_delivers_four_slow_jobs_concurrently() {
    let (listener, url) = server();
    let sandbox = Sandbox::new(Some(&url));
    let _daemon = sandbox.spawn();
    let mut client = Client::connect(&sandbox.endpoint(), Instant::now() + TIMEOUT).unwrap();
    for index in 0..4 {
        let job = job(format!("parallel-{index}"), &format!("parallel {index}"), 0);
        let reply = submit(&mut client, &request(&job));
        assert!(reply.success, "{reply:?}");
    }
    let mut streams = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    while streams.len() < 4 {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false).unwrap();
                stream.set_read_timeout(Some(TIMEOUT)).unwrap();
                streams.push(stream);
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(
                    Instant::now() < deadline,
                    "only {} deliveries started concurrently",
                    streams.len()
                );
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("webhook accept failed: {error}"),
        }
    }
    for mut stream in streams {
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
            .unwrap();
    }
    until(|| (sandbox.rpc("GetStatus", Value::Null)["pending"] == 0).then_some(()));
    for index in 0..4 {
        assert_eq!(
            sandbox.receipt(&format!("parallel-{index}"))["status"],
            "processed"
        );
    }
}
