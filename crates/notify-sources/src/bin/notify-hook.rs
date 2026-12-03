use notify_sources::{
    accept, adapter, adapters, mount_deepseek_desktop, Clock, CompletionPolicy, Error, HookCall,
    HookStatus, InstallContext, Result, SourceId, Transport,
};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let args = parse_args(std::env::args().skip(1))?;
    let mut ctx = InstallContext::from_environment()?;
    if let Some(root) = args.value("data-dir") {
        ctx.data_dir = std::path::absolute(root)?;
    }
    if let Some(endpoint) = args.value("daemon-endpoint") {
        ctx.transport = Transport::Daemon(PathBuf::from(endpoint));
    }
    match args.words.first().map(String::as_str) {
        None | Some("help") => {
            println!("notify-hook hooks status|install|uninstall|preview|mount [--target SOURCE]\nnotify-hook notify --source SOURCE --from-hook");
            Ok(())
        }
        Some("hooks") => hooks(&ctx, &args),
        Some("notify") if args.enabled("from-hook") => {
            if let Some(status) = managed_hook(&ctx, &args)? {
                return if status.success() {
                    Ok(())
                } else {
                    Err(Error::Invalid("managed hook failed".into()))
                };
            }
            notify(&ctx, &args)
        }
        Some(other) => Err(Error::Invalid(format!("unknown P2 command: {other}"))),
    }
}

fn managed_hook(ctx: &InstallContext, args: &Args) -> Result<Option<std::process::ExitStatus>> {
    let config = settings(ctx);
    let mode = &config["daemon"]["mode"];
    if mode == "standalone"
        || !ctx.data_dir.join("daemon/instance.lock").is_file()
            && mode != "auto"
            && config["daemon"]["standaloneFallback"] != false
    {
        return Ok(None);
    }
    let binary = ctx.executable.with_file_name(if cfg!(windows) {
        "ai-reminder.exe"
    } else {
        "ai-reminder"
    });
    if !binary.is_file() {
        return Ok(None);
    }
    // Keep the original Hook streams. The workspace CLI owns the durable P5 protocol,
    // shared Core delivery, and the legacy explicit-endpoint compatibility path.
    let mut child = std::process::Command::new(binary);
    child
        .args(["notify", "--from-hook", "--data-dir"])
        .arg(&ctx.data_dir);
    if let Transport::Daemon(endpoint) = &ctx.transport {
        child.arg("--daemon-endpoint").arg(endpoint);
    }
    for (name, aliases) in [
        ("source", &["source", "s"][..]),
        ("task", &["task", "message", "m"]),
        ("duration-ms", &["duration-ms"]),
        ("duration-minutes", &["duration-minutes"]),
        ("antigravity-event", &["antigravity-event"]),
    ] {
        if let Some(value) = aliases.iter().find_map(|key| args.value(key)) {
            child.arg(format!("--{name}={value}"));
        }
    }
    for flag in ["force", "skip-dedupe", "json"] {
        if args.enabled(flag) {
            child.arg(format!("--{flag}"));
        }
    }
    child.status().map(Some).map_err(Error::from)
}

fn emit_status(status: HookStatus) -> Result<Value> {
    let mut result = serde_json::to_value(&status)?;
    let map = result.as_object_mut().expect("serialized HookStatus");
    if let Some(Value::Object(details)) = map.remove("details") {
        map.extend(details);
    }
    Ok(result)
}

fn hooks(ctx: &InstallContext, args: &Args) -> Result<()> {
    let operation = args.words.get(1).map(String::as_str).unwrap_or("status");
    let target: Option<SourceId> = args
        .value("target")
        .or_else(|| args.value("t"))
        .map(str::parse)
        .transpose()?;
    if operation == "status" {
        let mut status = Map::new();
        for source in
            adapters().filter(|source| target.is_none_or(|target| source.source_id() == target))
        {
            let id = source.source_id();
            let value = if id == SourceId::Herdr && target.is_none() {
                json!({"supported":true})
            } else {
                match source.hook_status(ctx) {
                    Ok(status) => emit_status(status)?,
                    Err(error) => {
                        json!({"installed":false,"settingsPath":source.settings_path(ctx),"error":error.to_string()})
                    }
                }
            };
            status.insert(id.to_string(), value);
        }
        println!("{}", serde_json::to_string_pretty(&status)?);
        return Ok(());
    }
    let source = adapter(
        target
            .or_else(|| (operation == "preview").then_some(SourceId::Claude))
            .ok_or_else(|| Error::Invalid("--target is required".into()))?,
    );
    if operation == "preview" {
        println!("{}", source.preview_hooks(ctx)?);
        return Ok(());
    }
    let result = match operation {
        "install" => source.install_hooks(ctx),
        "uninstall" => source.uninstall_hooks(ctx),
        "mount" if source.source_id() == SourceId::Deepseek => mount_deepseek_desktop(ctx),
        _ => Err(Error::Invalid(format!(
            "unknown hooks operation {operation} for {}",
            source.source_id()
        ))),
    };
    match result {
        Ok(status) => {
            if args.enabled("json") || operation == "mount" {
                let mut value = emit_status(status)?;
                value["ok"] = json!(true);
                println!("{}", serde_json::to_string(&value)?);
            } else {
                println!(
                    "{operation}: {} -> {}",
                    source.source_id(),
                    status.settings_path.display()
                );
                if operation == "install" {
                    match source.source_id() {
                        SourceId::Codex => {
                            println!("请在 Codex 的 /hooks 中审核并信任新增 hooks。")
                        }
                        SourceId::Grok => println!("请重载 Grok hooks，并仅授权信任的项目。"),
                        SourceId::Deepseek => println!("{}", source.preview_hooks(ctx)?),
                        _ => (),
                    }
                }
            }
            Ok(())
        }
        Err(error) => {
            if args.enabled("json") || operation == "mount" {
                println!("{}", json!({"ok":false,"error":error.to_string()}));
            }
            Err(error)
        }
    }
}

fn notify(ctx: &InstallContext, args: &Args) -> Result<()> {
    let id: SourceId = args
        .value("source")
        .or_else(|| args.value("s"))
        .unwrap_or("claude")
        .parse()?;
    let source = adapter(id);
    let response = source.hook_response(args.value("antigravity-event"));
    let result = receive(ctx, args, id);
    if let Some(line) = response {
        let mut stdout = std::io::stdout().lock();
        writeln!(stdout, "{line}")?;
        stdout.flush()?;
    } else if !matches!(id, SourceId::Grok | SourceId::Zcode) {
        if let Ok(Some(receipt)) = &result {
            println!("{receipt:?}");
        }
    }
    result.map(|_| ())
}

fn receive(
    ctx: &InstallContext,
    args: &Args,
    id: SourceId,
) -> Result<Option<notify_sources::Receipt>> {
    let Some(mut value) = stdin_json()? else {
        return Ok(None);
    };
    if let Some(task) = args
        .value("task")
        .or_else(|| args.value("message"))
        .or_else(|| args.value("m"))
    {
        if value.is_object() && value["task_info"].is_null() {
            value["task_info"] = json!(task);
        }
    }
    let settings = settings(ctx);
    if id == SourceId::Claude
        && value["hookEventName"] == "stop"
        && std::env::var("GROK_HOOK_EVENT").as_deref() == Ok("stop")
        && source_enabled(&settings, SourceId::Grok)
        && adapter(SourceId::Grok)
            .hook_status(ctx)
            .is_ok_and(|s| s.installed)
    {
        return Ok(None);
    }
    let mut call = HookCall::new(value, Clock::now());
    call.antigravity_event = args.value("antigravity-event").map(str::to_owned);
    call.claude_only_interactive = settings["sources"]["claude"]["onlyInteractive"] != false;
    if matches!(id, SourceId::Grok | SourceId::Antigravity) && !source_enabled(&settings, id) {
        return Ok(None);
    }
    let source = adapter(id);
    let Some(hook) = source.parse_hook_event(call)? else {
        return Ok(None);
    };
    let Some(mut event) = source.normalize_event(hook, ctx)? else {
        return Ok(None);
    };
    if event.cwd.is_none() {
        event.cwd = std::env::current_dir().ok();
    }
    let duration = |key: &str| {
        args.value(key)
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v >= 0.0)
    };
    if matches!(
        id,
        SourceId::Claude | SourceId::Gemini | SourceId::Opencode | SourceId::Herdr
    ) {
        event.duration_ms = duration("duration-minutes")
            .map(|minutes| (minutes * 60_000.0) as u64)
            .or_else(|| duration("duration-ms").map(|ms| ms as u64));
    }
    let defaults = CompletionPolicy::default();
    let policy = CompletionPolicy {
        enabled: source_enabled(&settings, id),
        watch_only: settings["ui"]["notificationMode"]
            .as_str()
            .is_some_and(|mode| mode != "hooks"),
        min_duration_ms: (settings["sources"][id.as_str()]["minDurationMinutes"]
            .as_f64()
            .unwrap_or_default()
            .max(0.0)
            * 60_000.0) as u64,
        force: args.enabled("force")
            && matches!(
                id,
                SourceId::Claude | SourceId::Gemini | SourceId::Opencode | SourceId::Herdr
            ),
        dedupe_ms: std::env::var("NOTIFICATION_DEDUPE_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(defaults.dedupe_ms),
        skip_dedupe: args.enabled("skip-dedupe"),
    };
    if event.delay_ms > 0 && policy.enabled && !policy.watch_only {
        std::thread::sleep(Duration::from_millis(event.delay_ms));
    }
    accept(ctx, &event, policy).map(Some)
}

fn settings(ctx: &InstallContext) -> Value {
    let Ok(raw) = std::fs::read(ctx.data_dir.join("settings.json")) else {
        return Value::Null;
    };
    if let Some(bytes) = raw
        .strip_prefix(&[0xff, 0xfe])
        .or_else(|| raw.strip_prefix(&[0xfe, 0xff]))
    {
        let little = raw.starts_with(&[0xff, 0xfe]);
        let units: Vec<_> = bytes
            .chunks_exact(2)
            .map(|x| {
                if little {
                    u16::from_le_bytes([x[0], x[1]])
                } else {
                    u16::from_be_bytes([x[0], x[1]])
                }
            })
            .collect();
        return serde_json::from_str(
            String::from_utf16_lossy(&units).trim_start_matches('\u{feff}'),
        )
        .unwrap_or(Value::Null);
    }
    serde_json::from_slice(raw.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&raw))
        .unwrap_or(Value::Null)
}

fn source_enabled(settings: &Value, id: SourceId) -> bool {
    settings["sources"][id.as_str()]["enabled"]
        .as_bool()
        .unwrap_or(!matches!(
            id,
            SourceId::Deepseek | SourceId::Zcode | SourceId::Herdr
        ))
}

fn stdin_json() -> Result<Option<Value>> {
    let mut read = Vec::new();
    let (send, receive) = std::sync::mpsc::sync_channel(8);
    std::thread::spawn(move || {
        let mut input = std::io::stdin().lock();
        let mut block = [0; 8192];
        loop {
            match input.read(&mut block) {
                Ok(0) => break,
                Ok(size) => {
                    if send.send(Ok(block[..size].to_vec())).is_err() {
                        break;
                    }
                }
                Err(error) => {
                    let _ = send.send(Err(error));
                    break;
                }
            }
        }
    });
    let timeout = std::env::var("HOOK_STDIN_TIMEOUT_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|ms| *ms > 0)
        .unwrap_or(1500);
    let deadline = std::time::Instant::now() + Duration::from_millis(timeout);
    while let Ok(chunk) =
        receive.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
    {
        read.extend(chunk?);
        if read.len() > 1024 * 1024 {
            return Err(Error::Invalid("hook input exceeds 1 MiB".into()));
        }
    }
    Ok(serde_json::from_slice(&read).ok())
}

#[derive(Default)]
struct Args {
    words: Vec<String>,
    options: BTreeMap<String, Option<String>>,
}
impl Args {
    fn value(&self, name: &str) -> Option<&str> {
        self.options.get(name).and_then(|value| value.as_deref())
    }
    fn enabled(&self, name: &str) -> bool {
        self.options.contains_key(name)
    }
}

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Args> {
    let mut result = Args::default();
    let mut args = args.into_iter().peekable();
    while let Some(arg) = args.next() {
        if let Some(option) = arg.strip_prefix("--") {
            let (key, value) = if let Some((key, value)) = option.split_once('=') {
                (key, Some(value.to_owned()))
            } else {
                let value = args.next_if(|arg| !arg.starts_with("--"));
                (option, value)
            };
            if key.is_empty() {
                return Err(Error::Invalid("empty hook option".into()));
            }
            result.options.insert(key.to_owned(), value);
        } else {
            result.words.push(arg);
        }
    }
    Ok(result)
}
