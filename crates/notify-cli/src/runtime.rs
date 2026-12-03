use crate::{
    args::{
        flag, Autostart, Cli, Command, DaemonAction, HookAction, HookArgs, NotifyArgs, OpenArgs,
        RunArgs,
    },
    delivery::{self, Delivery},
};
use clap::{error::ErrorKind, Parser};
use notify_config::{Environment, Paths, Settings};
use notify_core::Session;
use notify_sources::{
    adapter, adapters, Clock, CompletionPolicy, HookCall, HookStatus, InstallContext, Platform,
    SourceId, Transport,
};
use notify_state::Store;
use notify_types::{now_ms, Event, EventKind, Notification, Origin, Task};
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::{
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command as Process, Stdio},
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const DEFAULT_TASK: &str = "任务已完成";
const HOOK_LIMIT: usize = 1024 * 1024;

pub fn entry() -> u8 {
    let arguments: Vec<_> = std::env::args_os().collect();
    if arguments
        .iter()
        .skip(1)
        .take_while(|a| *a != "--")
        .any(|arg| arg == "--h")
    {
        return finish(help().map(|_| 0));
    }
    let cli = match Cli::try_parse_from(arguments) {
        Ok(cli) => cli,
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
            ) =>
        {
            return finish(write_stdout(&error.to_string()).map(|_| 0));
        }
        Err(error) => {
            eprintln!("{error}");
            return 1;
        }
    };
    finish(run(cli))
}
fn finish(result: Result<u8>) -> u8 {
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("运行失败: {error}");
            1
        }
    }
}
fn help() -> Result<()> {
    use clap::CommandFactory;
    let mut out = Cli::command();
    write_stdout(&out.render_long_help().to_string())
}
fn write_stdout(text: &str) -> Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(text.as_bytes())?;
    if !text.ends_with('\n') {
        out.write_all(b"\n")?;
    }
    out.flush()?;
    Ok(())
}
fn emit_json(value: &impl Serialize, pretty: bool) -> Result<()> {
    let text = if pretty {
        serde_json::to_string_pretty(value)?
    } else {
        serde_json::to_string(value)?
    };
    write_stdout(&text)
}

pub struct Runtime {
    pub paths: Paths,
    pub env: Environment,
    pub settings: Settings,
    pub state: Store,
    json: bool,
    daemon: Option<PathBuf>,
}
fn run(cli: Cli) -> Result<u8> {
    let Some(command) = cli.command else {
        help()?;
        return Ok(0);
    };
    if matches!(command, Command::Help) {
        help()?;
        return Ok(0);
    }
    let (mut paths, mut env) = Paths::bootstrap()?;
    if let Some(path) = cli.data_dir {
        let path = std::path::absolute(path)?;
        let old_env = paths.data_dir.join(".env");
        for candidate in &mut paths.candidates {
            if *candidate == old_env && paths.explicit_env.as_ref() != Some(candidate) {
                *candidate = path.join(".env");
            }
        }
        if paths.recommended_env == old_env && paths.explicit_env.as_ref() != Some(&old_env) {
            paths.recommended_env = path.join(".env");
        }
        paths.data_dir = path;
        env = Environment::from_process().load(&paths.candidates, paths.explicit_env.as_deref());
    }
    let machine = flag(&cli.json);
    match command {
        Command::Paths => {
            emit_json(&paths.describe(), true)?;
            return Ok(0);
        }
        Command::EnvStatus { create_example } => {
            let status = paths.env_status(flag(&create_example));
            emit_json(&status, true)?;
            return Ok(u8::from(!status.ok));
        }
        Command::OpenFile(args) => return open(&paths, args, false),
        Command::OpenWatchLog(args) => return open(&paths, args, true),
        Command::Daemon { action } => {
            return daemon(notify_daemon::Profile::new(paths, env), action)
        }
        Command::Config { set, migrate } => {
            let settings = if set.is_some() || migrate {
                Settings::save_patch(
                    &paths,
                    &env,
                    set.map(|raw| serde_json::from_str(&raw)).transpose()?,
                )?
            } else {
                Settings::load(&paths, &env)
            };
            if let Some(warning) = &settings.warning {
                eprintln!("settings: {warning}");
            }
            emit_json(settings.value(), true)?;
            return Ok(0);
        }
        _ => (),
    }
    let settings = Settings::load(&paths, &env);
    if let Some(warning) = &settings.warning {
        eprintln!("settings: {warning}");
    }
    // These adapter APIs read the process environment. Set the effective dotenv values before any worker starts.
    for (key, value) in env.iter().filter(|(key, _)| {
        matches!(
            key.as_str(),
            "CLAUDE_HOOK_NOTIFY_DELAY_MS"
                | "ZCODE_SESSION_ID"
                | "CLAUDE_SESSION_ID"
                | "ZCODE_PROJECT_DIR"
                | "CLAUDE_PROJECT_DIR"
                | "GROK_HOOK_EVENT"
        )
    }) {
        if !value.contains('\0') {
            std::env::set_var(key, value);
        }
    }
    let runtime = Runtime {
        state: Store::new(paths.state()),
        paths,
        env,
        settings,
        json: machine,
        daemon: cli.daemon_endpoint,
    };
    match command {
        Command::Start(task) => {
            let record = runtime.state.start(
                &task.source,
                &runtime.paths.cwd,
                task.task.as_deref().unwrap_or(DEFAULT_TASK),
                now_ms(),
            )?;
            if machine {
                emit_json(&record, false)?;
            } else {
                write_stdout(&format!(
                    "已记录开始: {} ({})",
                    record.source,
                    record.cwd.display()
                ))?;
            }
        }
        Command::Stop(args) => {
            let duration = runtime
                .state
                .consume(&args.task.source, &runtime.paths.cwd)?
                .map(|start| now_ms().saturating_sub(start.started_at));
            runtime.direct(
                &args.task.source,
                args.task.task.as_deref().unwrap_or(DEFAULT_TASK),
                duration,
                flag(&args.force),
                flag(&args.skip_dedupe),
                false,
            )?;
        }
        Command::Notify(args) => {
            if flag(&args.from_hook) {
                runtime.hook(&args)?;
            } else {
                runtime.direct(
                    &args.task.source,
                    args.task.task.as_deref().unwrap_or(DEFAULT_TASK),
                    args.duration(),
                    flag(&args.force),
                    flag(&args.skip_dedupe),
                    false,
                )?;
            }
        }
        Command::Run(args) => return runtime.run_child(args),
        Command::Watch(args) => {
            crate::watch::run(&runtime, args)?;
        }
        Command::Hooks(args) => return runtime.hooks(args),
        Command::SummaryTest { source, notify } => {
            let mut result = delivery::summary(
                &runtime.settings,
                &runtime.env,
                "Summary test",
                "测试 AI 摘要配置是否可用",
                "这是一段用于验证 AI 摘要是否真正返回内容的测试输出。",
            );
            if flag(&notify) {
                let ok = result["ok"] == true;
                let title = if ok {
                    "AI 摘要测试成功"
                } else {
                    "AI 摘要测试失败"
                };
                let mut event = runtime.direct_event(&source, title, None);
                if let EventKind::TaskCompleted(task) = &mut event.kind {
                    task.output = result["summary"]
                        .as_str()
                        .or_else(|| result["error"].as_str())
                        .unwrap_or_default()
                        .into();
                    task.skip_summary = true;
                }
                if let Some(note) = Session::default().apply(&event) {
                    let report = runtime.deliver(&note, true, false, false)?;
                    result["notification"] = json!({"skipped":report.skipped,"reason":report.reason,"results":report.results});
                }
            }
            emit_json(&result, true)?;
        }
        Command::TelegramCheck => {
            let result = delivery::telegram_check(&runtime.settings, &runtime.env);
            emit_json(&result, true)?;
            return Ok(u8::from(result["ok"] != true));
        }
        _ => unreachable!("handled before settings load"),
    }
    Ok(0)
}

impl Runtime {
    pub fn profile(&self) -> notify_daemon::Profile {
        notify_daemon::Profile {
            paths: self.paths.clone(),
            env: self.env.clone(),
            settings: self.settings.clone(),
        }
    }
    pub fn deliver(
        &self,
        note: &Notification,
        force: bool,
        skip_dedupe: bool,
        bridge: bool,
    ) -> Result<Delivery> {
        Ok(delivery::deliver(
            &self.settings,
            &self.env,
            &self.state,
            note,
            force,
            skip_dedupe,
            bridge && !self.json,
        )?)
    }
    pub fn source_context(&self) -> InstallContext {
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
        .filter_map(|key| {
            self.env.nonempty(key).map(|value| {
                let path = if key == "DSH_HOME" && value.starts_with('~') {
                    PathBuf::from(value)
                } else {
                    self.paths.cwd.join(value)
                };
                (key.to_owned(), path)
            })
        })
        .collect();
        InstallContext {
            home: self.paths.home.clone(),
            data_dir: self.paths.data_dir.clone(),
            executable: self.paths.exe.clone(),
            platform: Platform::current(),
            transport: self
                .daemon
                .clone()
                .map_or(Transport::Standalone, Transport::Daemon),
            overrides,
        }
    }

    fn direct_event(&self, source: &str, title: &str, duration: Option<u64>) -> Event {
        let mut event = Event::new(
            if source.is_empty() { "claude" } else { source },
            notify_state::task_key(source, &self.paths.cwd),
            Origin::Cli,
            EventKind::TaskCompleted(Task {
                title: title.into(),
                duration_ms: duration,
                ..Task::default()
            }),
        );
        event.cwd = Some(self.paths.cwd.clone());
        event
    }
    fn direct(
        &self,
        source: &str,
        title: &str,
        duration: Option<u64>,
        force: bool,
        skip: bool,
        failed: bool,
    ) -> Result<()> {
        let mut event = self.direct_event(source, title, duration);
        if let EventKind::TaskCompleted(task) = &event.kind {
            if failed {
                event.kind = EventKind::TaskFailed(task.clone());
            }
        }
        if let Some(note) = Session::default().apply(&event) {
            let report = self.deliver(&note, force, skip, true)?;
            self.render(&report)?;
        }
        Ok(())
    }

    fn render(&self, report: &Delivery) -> Result<()> {
        if self.json {
            emit_json(report, false)
        } else {
            for line in report.lines() {
                write_stdout(&line)?;
            }
            Ok(())
        }
    }

    fn hook(&self, args: &NotifyArgs) -> Result<()> {
        let source: SourceId = args.task.source.parse()?;
        let handler = adapter(source);
        let ack = handler.hook_response(args.antigravity_event.as_deref());
        let quiet = matches!(source, SourceId::Grok | SourceId::Zcode) || ack.is_some();
        let result = self.handle_hook(args, source, quiet);
        if let Some(ack) = ack {
            write_stdout(ack)?;
        }
        result
    }

    fn handle_hook(&self, args: &NotifyArgs, source: SourceId, quiet: bool) -> Result<()> {
        let timeout = self
            .env
            .nonempty("HOOK_STDIN_TIMEOUT_MS")
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|n| *n > 0)
            .unwrap_or(1500);
        let Some(mut input) = read_hook(timeout)? else {
            return Ok(());
        };
        if let Some(task) = &args.task.task {
            if input["task_info"].is_null() {
                input["task_info"] = json!(task);
            }
        }
        if source == SourceId::Claude
            && input["hookEventName"] == "stop"
            && self.env.get("GROK_HOOK_EVENT") == Some("stop")
            && self.settings.source_enabled("grok")
            && adapter(SourceId::Grok)
                .hook_status(&self.source_context())
                .is_ok_and(|status| status.installed)
        {
            return Ok(());
        }
        if matches!(source, SourceId::Grok | SourceId::Antigravity)
            && !self.settings.source_enabled(&source.to_string())
        {
            return Ok(());
        }
        let mut call = HookCall::new(input, Clock::now());
        call.antigravity_event.clone_from(&args.antigravity_event);
        call.claude_only_interactive = self.settings.source("claude")["onlyInteractive"] != false;
        let handler = adapter(source);
        let context = self.source_context();
        let Some(raw) = handler.parse_hook_event(call)? else {
            return Ok(());
        };
        let Some(mut normalized) = handler.normalize_event(raw, &context)? else {
            return Ok(());
        };
        if normalized.cwd.is_none() {
            normalized.cwd = Some(self.paths.cwd.clone());
        }
        let accepts_flags = matches!(
            source,
            SourceId::Claude | SourceId::Gemini | SourceId::Opencode | SourceId::Herdr
        );
        if accepts_flags {
            normalized.duration_ms = args.duration().or(normalized.duration_ms);
        }
        let force = accepts_flags && flag(&args.force);
        let skip = flag(&args.skip_dedupe);
        let delay =
            if self.settings.source_enabled(&source.to_string()) && !self.settings.watch_only() {
                normalized.delay_ms
            } else {
                0
            };
        let managed = self.profile();
        let managed_endpoint = managed.endpoint()?;
        if self
            .daemon
            .as_ref()
            .is_some_and(|endpoint| endpoint != &managed_endpoint)
        {
            if delay > 0 {
                std::thread::sleep(Duration::from_millis(delay));
            }
            notify_sources::accept(
                &context,
                &normalized,
                CompletionPolicy {
                    enabled: self.settings.source_enabled(&source.to_string()),
                    watch_only: self.settings.watch_only(),
                    min_duration_ms: self.settings.threshold_ms(&source.to_string()),
                    force,
                    dedupe_ms: self.settings.dedupe_ms(&self.env),
                    skip_dedupe: skip,
                },
            )?;
            return Ok(());
        }
        let event = notify_watch::core_event(normalized);
        if self.settings.value()["daemon"]["mode"] != "standalone"
            && matches!(
                event.kind,
                EventKind::TaskCompleted(_)
                    | EventKind::TaskFailed(_)
                    | EventKind::UserInputRequired(_)
            )
        {
            let job = notify_daemon::Job::new(event, force, skip, delay);
            match notify_daemon::send_hook(&managed, &managed_endpoint, &job)? {
                notify_daemon::HookDispatch::Receipt(receipt) => {
                    if !quiet && self.json {
                        emit_json(&receipt, false)?;
                    } else if !quiet {
                        write_stdout("Daemon 已持久化事件")?;
                    }
                    return Ok(());
                }
                notify_daemon::HookDispatch::Standalone => {
                    return self.finish_hook(&job.event, force, skip, quiet, delay)
                }
            }
        }
        self.finish_hook(&event, force, skip, quiet, delay)
    }

    fn finish_hook(
        &self,
        event: &Event,
        force: bool,
        skip: bool,
        quiet: bool,
        delay: u64,
    ) -> Result<()> {
        if delay > 0 {
            std::thread::sleep(Duration::from_millis(delay));
        }
        if let Some(note) = Session::default().apply(event) {
            let report = self.deliver(&note, force, skip, !quiet)?;
            if quiet {
                for line in report.lines() {
                    eprintln!("{line}");
                }
            } else {
                self.render(&report)?;
            }
        }
        Ok(())
    }

    fn hooks(&self, args: HookArgs) -> Result<u8> {
        let action = args.action.unwrap_or(HookAction::Status);
        let context = self.source_context();
        if matches!(action, HookAction::Status) {
            let mut out = Map::new();
            let targeted = match args.target.as_deref() {
                Some("herdr" | "grok" | "antigravity") => args.target.as_deref(),
                _ => None,
            };
            for handler in
                adapters().filter(|a| targeted.is_none_or(|id| a.source_id().as_str() == id))
            {
                let id = handler.source_id();
                let status = if id == SourceId::Herdr && targeted.is_none() {
                    json!({"supported":true})
                } else {
                    handler.hook_status(&context).map(hook_status).unwrap_or_else(|e| {
                        eprintln!("{id}: {e}");
                        json!({"installed":false,"settingsPath":handler.settings_path(&context)})
                    })
                };
                out.insert(id.to_string(), status);
            }
            emit_json(&out, true)?;
            return Ok(0);
        }
        if matches!(action, HookAction::Preview) {
            let target = args
                .target
                .and_then(|id| id.parse().ok())
                .unwrap_or(SourceId::Claude);
            write_stdout(&adapter(target).preview_hooks(&context)?)?;
            return Ok(0);
        }
        let target: SourceId = args
            .target
            .as_deref()
            .ok_or_else(|| io::Error::other("请指定 --target"))?
            .parse()?;
        let handler = adapter(target);
        let mutation = match action {
            HookAction::Install => handler.install_hooks(&context),
            HookAction::Uninstall => handler.uninstall_hooks(&context),
            HookAction::Mount if target == SourceId::Deepseek => {
                notify_sources::mount_deepseek_desktop(&context)
            }
            HookAction::Mount => {
                emit_json(
                    &json!({"ok":false,"errorCode":"INVALID_TARGET","error":"请指定 --target deepseek"}),
                    false,
                )?;
                return Ok(1);
            }
            _ => unreachable!(),
        };
        let json = matches!(action, HookAction::Mount)
            || self.json
                && (matches!(action, HookAction::Install)
                    || matches!(target, SourceId::Deepseek | SourceId::Antigravity));
        match mutation {
            Ok(status) => {
                if json {
                    if matches!(action, HookAction::Mount) {
                        let mut value = hook_status(status);
                        value["ok"] = json!(true);
                        value["requiresRestart"] = json!(true);
                        emit_json(&value, false)?;
                    } else {
                        emit_json(&json!({"ok":true}), false)?;
                    }
                } else if matches!(action, HookAction::Install) {
                    let label = if target == SourceId::Deepseek {
                        "已生成本地插件".into()
                    } else {
                        format!("已安装 {target} 集成")
                    };
                    write_stdout(&format!("{label} -> {}", status.settings_path.display()))?;
                    match target {
                        SourceId::Codex => write_stdout("请在 Codex 的 /hooks 中审核并信任新增 hooks。")?,
                        SourceId::Grok => write_stdout("请在 Grok 的 /hooks 中按 r 重载。对于你信任的项目，使用 /hooks-trust 授权。")?,
                        SourceId::Deepseek => write_stdout(&handler.preview_hooks(&context)?)?,
                        _ => (),
                    }
                } else {
                    write_stdout(&format!("已卸载 {target} 集成"))?;
                }
            }
            Err(error) => {
                if json {
                    let expose = matches!(target, SourceId::Antigravity)
                        || !matches!(action, HookAction::Install);
                    let mut value = json!({"ok":false});
                    if expose {
                        value["error"] = json!(error.to_string());
                    }
                    emit_json(&value, false)?;
                }
                eprintln!("{error}");
                return Ok(1);
            }
        }
        Ok(0)
    }

    fn run_child(&self, args: RunArgs) -> Result<u8> {
        let Some((program, rest)) = args.argv.split_first() else {
            return Err(io::Error::other(
                "缺少要执行的命令。示例：run --source codex -- codex <args...>",
            )
            .into());
        };
        let begin = Instant::now();
        let exec = |child: &mut Process| -> io::Result<Option<i32>> {
            child.stdin(Stdio::inherit());
            if self.json {
                let output = child.output()?;
                io::stderr().write_all(&output.stdout)?;
                io::stderr().write_all(&output.stderr)?;
                Ok(output.status.code())
            } else {
                Ok(child.status()?.code())
            }
        };
        let mut cmd = Process::new(program);
        cmd.args(rest);
        let status = exec(&mut cmd);
        #[cfg(windows)]
        let status = if status
            .as_ref()
            .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
        {
            let mut cmd = Process::new(self.env.get("ComSpec").unwrap_or("cmd.exe"));
            use std::os::windows::process::CommandExt;
            let joined = args
                .argv
                .iter()
                .map(|arg| cmd_quote(&arg.to_string_lossy()))
                .collect::<Vec<_>>()
                .join(" ");
            exec(
                cmd.args(["/d", "/s", "/c"])
                    .raw_arg(format!("\"{joined}\"")),
            )
        } else {
            status
        };
        let code = match status {
            Ok(value) => value.unwrap_or(0),
            Err(error) => {
                eprintln!("{error}");
                127
            }
        };
        let preview = args
            .argv
            .iter()
            .map(|a| a.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ");
        let preview = preview.chars().take(120).collect::<String>();
        let title = args.task.task.unwrap_or_else(|| {
            if code == 0 {
                format!("完成: {preview}")
            } else {
                format!("失败(退出码 {code}): {preview}")
            }
        });
        self.direct(
            &args.task.source,
            &title,
            Some(begin.elapsed().as_millis() as u64),
            flag(&args.force),
            false,
            code != 0,
        )?;
        Ok(code as u8)
    }
}

#[cfg(windows)]
fn cmd_quote(value: &str) -> String {
    if value
        .chars()
        .any(|c| c.is_whitespace() || matches!(c, '"' | '&' | '|' | '<' | '>'))
        || value.is_empty()
    {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}

fn hook_status(status: HookStatus) -> Value {
    let mut value = json!({"installed":status.installed,"settingsPath":status.settings_path});
    if let Some(enabled) = status.hooks_enabled {
        value["hooksEnabled"] = json!(enabled);
    }
    if let Some(Value::Object(details)) = status.details {
        value.as_object_mut().expect("object").extend(details);
    }
    value
}

fn daemon(profile: notify_daemon::Profile, action: DaemonAction) -> Result<u8> {
    use notify_daemon::{service, successful, unavailable};
    use service::Action;
    let (result, exit) = match action {
        DaemonAction::Serve => {
            notify_daemon::run_server(profile)?;
            return Ok(0);
        }
        DaemonAction::Start => (profile.start()?, 0),
        DaemonAction::Stop => {
            let value = profile.stop()?;
            let exit = u8::from(value["running"] == true);
            (value, exit)
        }
        DaemonAction::Restart => {
            if profile.stop()?["running"] == true {
                return Err(io::Error::other("daemon shutdown still in progress").into());
            }
            (profile.start()?, 0)
        }
        DaemonAction::Status { ref event_id } => match profile.request(
            "GetStatus",
            event_id
                .as_ref()
                .map_or(Value::Null, |id| json!({"event_id":id})),
        ) {
            Ok(reply) => (successful(reply)?, 0),
            Err(error) if unavailable(&error) => {
                let live = profile.locked()?;
                (json!({"running":live,"reachable":false}), 0)
            }
            Err(error) => return Err(error.into()),
        },
        DaemonAction::Health => match profile.request("GetStatus", Value::Null) {
            Ok(reply) => {
                let status = successful(reply)?;
                (json!({"healthy":true,"status":status}), 0)
            }
            Err(error) if unavailable(&error) => {
                (json!({"healthy":false,"running":profile.locked()?}), 1)
            }
            Err(error) => return Err(error.into()),
        },
        DaemonAction::Install => (service::control(&profile, Action::Install)?, 0),
        DaemonAction::Uninstall => (service::control(&profile, Action::Uninstall)?, 0),
        DaemonAction::Autostart { mode } => (
            service::control(
                &profile,
                match mode {
                    Autostart::Status => Action::Status,
                    Autostart::On => Action::Enable,
                    Autostart::Off => Action::Disable,
                },
            )?,
            0,
        ),
        DaemonAction::ReloadConfig => (
            successful(profile.request("ReloadConfig", Value::Null)?)?,
            0,
        ),
        DaemonAction::WatchStatus => (successful(profile.request("WatchStatus", Value::Null)?)?, 0),
        DaemonAction::TestNotification { source, title } => (
            successful(
                profile.request("TestNotification", json!({"source":source,"title":title}))?,
            )?,
            0,
        ),
    };
    emit_json(&result, false)?;
    Ok(exit)
}

fn read_hook(timeout: u64) -> io::Result<Option<Value>> {
    let (tx, rx) = std::sync::mpsc::sync_channel(4);
    std::thread::spawn(move || {
        let mut stdin = io::stdin().lock();
        let mut chunk = [0; 8192];
        loop {
            match stdin.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    if tx.send(Ok(chunk[..n].to_vec())).is_err() {
                        break;
                    }
                }
                Err(error) => {
                    let _ = tx.send(Err(error));
                    break;
                }
            }
        }
    });
    let mut bytes = Vec::new();
    let bound = Duration::from_millis(timeout.clamp(1, 120_000));
    let deadline = Instant::now() + bound;
    while let Ok(chunk) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        bytes.extend(chunk?);
        if bytes.len() > HOOK_LIMIT {
            return Err(io::Error::other("hook input exceeds 1 MiB"));
        }
    }
    Ok(serde_json::from_slice::<Value>(&bytes)
        .ok()
        .filter(Value::is_object))
}

fn open(paths: &Paths, args: OpenArgs, watch: bool) -> Result<u8> {
    let log = watch.then(|| paths.latest_log()).flatten();
    let log_ready = log.is_some();
    let path = if watch {
        log.unwrap_or_else(|| paths.data_dir.clone())
    } else {
        args.positional
            .or(args.path)
            .ok_or_else(|| io::Error::other("missing file path"))?
    };
    let target = paths.cwd.join(path);
    if !target.exists() {
        return Err(io::Error::other(format!("File does not exist: {}", target.display())).into());
    }
    start_opener(&target, log_ready || flag(&args.text))?;
    let result = if watch {
        json!({"ok":true,"logReady":log_ready})
    } else {
        json!({"ok":true})
    };
    emit_json(&result, false)?;
    Ok(0)
}
fn start_opener(path: &Path, text: bool) -> io::Result<()> {
    let exec = if cfg!(windows) {
        if text {
            "notepad.exe"
        } else {
            "explorer.exe"
        }
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    Process::new(exec)
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
}
