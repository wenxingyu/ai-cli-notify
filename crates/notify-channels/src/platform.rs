use super::{truncate, Outcome, Stage};
use notify_config::{number, string, truthy, Environment, Settings};
use notify_core::format_duration;
use notify_types::{Notification, NotificationKind, Origin};
use regex::{Captures, Regex};
#[cfg(any(not(windows), test))]
use std::path::PathBuf;
use std::{path::Path, sync::OnceLock, time::Duration};
#[cfg(not(windows))]
use std::{
    process::{Command, Stdio},
    time::Instant,
};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::run_windows_popup;

pub(super) fn available(channel: &str, env: &Environment) -> bool {
    if cfg!(any(windows, target_os = "macos")) || wsl(env) {
        return true;
    }
    cfg!(target_os = "linux") && matches!(channel, "desktop" | "sound")
}

fn wsl(env: &Environment) -> bool {
    cfg!(target_os = "linux")
        && (env.first(&["WSL_INTEROP", "WSL_DISTRO_NAME"]).is_some()
            || std::fs::read_to_string("/proc/sys/kernel/osrelease")
                .is_ok_and(|value| value.to_ascii_lowercase().contains("microsoft")))
}

#[derive(Clone, Copy)]
pub(super) enum Problem {
    Unavailable,
    Denied,
    Failed,
    Timeout,
}

impl Problem {
    fn message(self) -> &'static str {
        match self {
            Self::Unavailable => "platform notification service is unavailable",
            Self::Denied => "system notifications are disabled or permission was denied",
            Self::Failed => "platform notification failed",
            Self::Timeout => "platform notification timeout",
        }
    }
    fn stage(self) -> Stage {
        match self {
            Self::Unavailable => Stage::NotSent,
            Self::Timeout => Stage::Unknown,
            _ => Stage::Rejected,
        }
    }
}

pub(super) fn send(
    channel: &'static str,
    settings: &Settings,
    env: &Environment,
    note: &Notification,
    bridge: bool,
) -> Outcome {
    let result = match channel {
        "desktop" => desktop(settings, env, note, bridge),
        "sound" => sound(settings, env, &note.task.title),
        _ => Err(Problem::Unavailable),
    };
    match result {
        Ok(()) => Outcome::from(channel, Stage::Sent, Ok(())),
        Err(error) => Outcome::failed(channel, error.stage(), error.message()),
    }
}

#[cfg(not(windows))]
fn run(command: &mut Command, timeout: Duration) -> Result<(), Problem> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| Problem::Unavailable)?;
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait().map_err(|_| Problem::Failed)? {
            return if status.success() {
                Ok(())
            } else if status.code() == Some(2) {
                Err(Problem::Denied)
            } else {
                Err(Problem::Failed)
            };
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Problem::Timeout);
        }
        std::thread::sleep(remaining.min(Duration::from_millis(20)));
    }
}

#[cfg(not(windows))]
fn ps_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''").replace('\0', ""))
}

#[cfg(not(windows))]
fn powershell(env: &Environment, script: &str) -> Command {
    let program = if wsl(env) {
        let installed =
            PathBuf::from("/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe");
        if installed.is_file() {
            installed
        } else {
            PathBuf::from("powershell.exe")
        }
    } else {
        PathBuf::from("powershell.exe")
    };
    let encoded = encoded_powershell_script(script);
    let mut command = Command::new(program);
    command.args(["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded]);
    command
}

#[cfg(not(windows))]
fn encoded_powershell_script(script: &str) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(
        script
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    )
}

fn desktop_english(settings: &Settings) -> bool {
    settings.value()["ui"]["language"]
        .as_str()
        .is_some_and(|lang| lang.to_ascii_lowercase().starts_with("en"))
}

fn is_claude_completion(note: &Notification) -> bool {
    note.kind == NotificationKind::Complete
        && note.source == "claude"
        && matches!(note.origin, Origin::Hook | Origin::Watch)
}

pub(super) fn desktop_titles(settings: &Settings, note: &Notification) -> (String, String) {
    let english = desktop_english(settings);
    match note.kind {
        NotificationKind::Confirm => {
            if english {
                (
                    "Confirmation needed".into(),
                    "Please confirm in the workspace".into(),
                )
            } else {
                ("确认提醒".into(), "请确认任务结果".into())
            }
        }
        NotificationKind::Error => {
            let summary: String = note
                .task
                .output
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .take(4)
                .collect::<Vec<_>>()
                .join("\n")
                .chars()
                .take(280)
                .collect();
            let body = if summary.is_empty() {
                if english {
                    "See the session for details".into()
                } else {
                    "请查看会话输出详情".into()
                }
            } else {
                summary
            };
            (note.task.title.clone(), body)
        }
        NotificationKind::Complete if is_claude_completion(note) => {
            let completion = DesktopCard::new(note, english);
            (completion.title(), completion.body())
        }
        NotificationKind::Complete => {
            let duration = note
                .task
                .duration_ms
                .map(|ms| {
                    format!(
                        "{}{}",
                        if english { "Duration: " } else { "耗时：" },
                        format_duration(ms)
                    )
                })
                .unwrap_or_default();
            (note.task.title.clone(), duration)
        }
    }
}

#[derive(serde::Serialize)]
#[cfg_attr(windows, derive(serde::Deserialize))]
struct DesktopCard {
    heading: String,
    context: String,
    result: String,
    prompt: String,
    duration: String,
    english: bool,
}

impl DesktopCard {
    fn new(note: &Notification, english: bool) -> Self {
        let (heading, project) = if is_claude_completion(note) && note.task.title == "Claude 完成"
        {
            let status = if english {
                "Claude completed"
            } else {
                "Claude 已完成"
            };
            let project = note
                .cwd
                .as_deref()
                .and_then(Path::file_name)
                .map(|name| completion_preview(&name.to_string_lossy(), 40))
                .unwrap_or_default();
            (status.into(), project)
        } else {
            (note.task.title.clone(), String::new())
        };
        Self {
            heading,
            context: project,
            result: completion_preview(&plain_reply(&note.task.output), 120),
            prompt: completion_preview(&note.task.user_text, 65),
            duration: note
                .task
                .duration_ms
                .map(format_duration)
                .unwrap_or_default(),
            english,
        }
    }

    #[cfg(windows)]
    fn for_windows(note: &Notification, settings: &Settings) -> Self {
        let mut card = Self::new(note, desktop_english(settings));
        let source = super::source_name(&note.source);
        let project = note
            .cwd
            .as_deref()
            .filter(|_| note.origin != Origin::Cli)
            .and_then(Path::file_name)
            .map(|name| completion_preview(&name.to_string_lossy(), 40));
        card.context = match project {
            Some(project) => format!("{source} · {project}"),
            None => source.into(),
        };
        match note.kind {
            NotificationKind::Confirm => {
                let (title, body) = desktop_titles(settings, note);
                card.heading = title;
                if card.result.is_empty() {
                    card.result = body;
                }
            }
            NotificationKind::Error => {
                if card.result.is_empty() {
                    card.result = desktop_titles(settings, note).1;
                }
                card.heading = if card.english {
                    "Task failed"
                } else {
                    "任务失败"
                }
                .into();
                if card.prompt.is_empty() {
                    card.prompt = completion_preview(&note.task.title, 65);
                }
            }
            NotificationKind::Complete if card.heading.trim().is_empty() => {
                card.heading = if card.english {
                    "Task completed"
                } else {
                    "任务已完成"
                }
                .into();
            }
            NotificationKind::Complete => (),
        }
        card
    }

    fn title(&self) -> String {
        if self.context.is_empty() {
            self.heading.clone()
        } else {
            format!("{} · {}", self.heading, self.context)
        }
    }

    fn body(&self) -> String {
        let (result, task, duration) = if self.english {
            ("Result: ", "Task: ", "Duration: ")
        } else {
            ("结果：", "任务：", "耗时：")
        };
        [
            (result, &self.result),
            (task, &self.prompt),
            (duration, &self.duration),
        ]
        .into_iter()
        .filter(|(_, text)| !text.is_empty())
        .map(|(label, text)| format!("{label}{text}"))
        .collect::<Vec<_>>()
        .join("\n")
    }
}

fn plain_reply(value: &str) -> std::borrow::Cow<'_, str> {
    static MARKUP: OnceLock<Regex> = OnceLock::new();
    MARKUP
        .get_or_init(|| {
            Regex::new(concat!(
                r"(?m)^[ \t]{0,3}(?:#{1,6}[ \t]+|[-*+>][ \t]+|\x60{3,}[^\n]*)",
                r"|\*\*([^*\n]+)\*\*|__([^_\n]+)__|\x60([^\x60\n]+)\x60",
                r"|!?\[([^\]\n]+)\]\([^\)\n]+\)",
            ))
            .expect("static desktop preview pattern")
        })
        .replace_all(value, |capture: &Captures<'_>| {
            capture
                .iter()
                .skip(1)
                .flatten()
                .next()
                .map_or("", |m| m.as_str())
                .to_owned()
        })
}

fn completion_preview(value: &str, limit: usize) -> String {
    let line: String = value
        .split(|ch: char| ch.is_whitespace() || ch.is_control())
        .filter(|word| !word.is_empty())
        .enumerate()
        .flat_map(|(index, word)| (index != 0).then_some(' ').into_iter().chain(word.chars()))
        .take(limit + 1)
        .collect();
    truncate(&line, limit, "…")
}

fn desktop(
    settings: &Settings,
    env: &Environment,
    note: &Notification,
    bridge: bool,
) -> Result<(), Problem> {
    #[cfg(windows)]
    {
        let _ = bridge;
        let card = DesktopCard::for_windows(note, settings);
        let focus = windows::FocusRequest::from_settings(settings, env, note.cwd.as_deref());
        let dark = match settings.value()["ui"]["theme"].as_str() {
            Some("dark") => true,
            Some("light") => false,
            _ => windows::dark_theme(),
        };
        windows::persistent_popup(&card, &note.source, dark, focus)
    }
    #[cfg(not(windows))]
    {
        let cfg = &settings.value()["channels"]["desktop"];
        let timeout = Duration::from_millis(
            number(&cfg["balloonMs"])
                .unwrap_or(3000.0)
                .clamp(500.0, 12000.0) as u64,
        );
        let (title, body) = desktop_titles(settings, note);
        if cfg!(target_os = "macos") {
            if bridge && env.get("AI_CLI_COMPLETE_NOTIFY_DESKTOP_STDOUT") == Some("1") {
                println!(
                    "__AI_CLI_COMPLETE_NOTIFY_DESKTOP__{}",
                    serde_json::json!({"title":title,"body":body})
                );
                return Ok(());
            }
            return run(Command::new("/usr/bin/osascript").args(["-e",
                "on run argv\ndisplay notification (item 2 of argv) with title (item 1 of argv)\nend run",
                "--", &title, &body]), Duration::from_secs(5));
        }
        if wsl(env) {
            let xml = ps_literal(&toast_xml(&title, &body));
            let app = ps_literal(
                env.nonempty("DESKTOP_APP_USER_MODEL_ID")
                    .or_else(|| string(&cfg["appUserModelId"]))
                    .unwrap_or("AI.CLI.Notify"),
            );
            let script = format!(
                r#"
$ErrorActionPreference = 'Stop'
[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType=WindowsRuntime] | Out-Null
[Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType=WindowsRuntime] | Out-Null
$doc = New-Object Windows.Data.Xml.Dom.XmlDocument
$doc.LoadXml({xml})
$notifier = [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier({app})
if ($notifier.Setting -ne 'Enabled') {{ exit 2 }}
$toast = [Windows.UI.Notifications.ToastNotification]::new($doc)
$notifier.Show($toast)
"#
            );
            match run(&mut powershell(env, &script), Duration::from_secs(5)) {
                Ok(()) => return Ok(()),
                Err(Problem::Unavailable | Problem::Failed) => (),
                Err(error) => return Err(error),
            }
        }
        let urgency = if note.kind == NotificationKind::Error {
            "critical"
        } else {
            "normal"
        };
        run(
            Command::new("notify-send").args([
                "--app-name=AI CLI Notify",
                &format!("--urgency={urgency}"),
                &format!("--expire-time={}", timeout.as_millis()),
                "--",
                &title,
                &body,
            ]),
            Duration::from_secs(5),
        )
    }
}

#[cfg(any(not(windows), test))]
fn toast_xml(title: &str, body: &str) -> String {
    fn escape(text: &str) -> String {
        text.chars()
            .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\r' | '\t'))
            .collect::<String>()
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    }
    format!("<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual><audio silent=\"true\"/></toast>", escape(title), escape(body))
}

fn sound(settings: &Settings, env: &Environment, title: &str) -> Result<(), Problem> {
    let cfg = &settings.value()["channels"]["sound"];
    let volume = number(&cfg["volume"]).unwrap_or(100.0).clamp(0.0, 100.0) as u32;
    if volume == 0 {
        return Ok(());
    }
    let fallback = truthy(&cfg["fallbackBeep"]);
    let custom = truthy(&cfg["useCustom"])
        .then(|| string(&cfg["customPath"]))
        .flatten();
    let timeout = Duration::from_secs(12);
    if let Some(path) = custom {
        let result = play_file(env, Path::new(path), volume, timeout);
        if result.is_err() && fallback {
            let _ = beep(env);
        }
        return result;
    }
    if !truthy(&cfg["tts"]) {
        return beep(env);
    }
    let title: String = title.chars().take(200).collect();
    #[cfg(windows)]
    let result = windows::speak(&title, volume, timeout);
    #[cfg(not(windows))]
    let result = if cfg!(target_os = "macos") {
        run(Command::new("/usr/bin/say").args(["--", &title]), timeout)
    } else if wsl(env) {
        run(&mut powershell(env, &format!(
            "$ErrorActionPreference = 'Stop'; Add-Type -AssemblyName System.Speech; $voice = New-Object System.Speech.Synthesis.SpeechSynthesizer; try {{ $voice.Volume = {volume}; $voice.Speak({}) }} finally {{ $voice.Dispose() }}", ps_literal(&title)
        )), timeout)
    } else {
        run(
            Command::new("spd-say").args([
                "--wait",
                &format!("--volume={}", volume as i32 - 100),
                "--",
                &title,
            ]),
            timeout,
        )
    };
    if result.is_ok() || fallback {
        let _ = beep(env);
    }
    result
}

fn play_file(
    env: &Environment,
    path: &Path,
    volume: u32,
    timeout: Duration,
) -> Result<(), Problem> {
    #[cfg(windows)]
    {
        let _ = env;
        windows::play_file(path, volume, timeout)
    }
    #[cfg(not(windows))]
    {
        if cfg!(target_os = "macos") {
            return run(
                Command::new("/usr/bin/afplay")
                    .args(["-v", &format!("{:.2}", f64::from(volume) / 100.0)])
                    .arg(path),
                timeout,
            );
        }
        if wsl(env) {
            let path = ps_literal(&windows_path(&path.to_string_lossy()));
            let script = format!(
                r#"
$ErrorActionPreference = 'Stop'
$player = New-Object -ComObject WMPlayer.OCX
$player.URL = [IO.Path]::GetFullPath({path})
$player.settings.volume = {volume}
try {{
    $player.controls.play()
    $until = [DateTime]::UtcNow.AddSeconds(2)
    while ($player.playState -ne 3 -and [DateTime]::UtcNow -lt $until) {{ Start-Sleep -Milliseconds 20 }}
    if ($player.playState -ne 3) {{ throw 'Audio unavailable' }}
    while ($player.playState -eq 3) {{ Start-Sleep -Milliseconds 50 }}
}} finally {{ $player.close() }}
"#
            );
            return run(&mut powershell(env, &script), timeout);
        }
        run(
            Command::new("paplay")
                .arg(format!("--volume={}", u64::from(volume) * 65536 / 100))
                .arg("--")
                .arg(path),
            timeout,
        )
    }
}

fn beep(env: &Environment) -> Result<(), Problem> {
    #[cfg(windows)]
    {
        let _ = env;
        windows::beep()
    }
    #[cfg(not(windows))]
    {
        let timeout = Duration::from_secs(3);
        if cfg!(target_os = "macos") {
            run(
                Command::new("/usr/bin/osascript").args(["-e", "beep 1"]),
                timeout,
            )
        } else if wsl(env) {
            run(&mut powershell(env, "[Console]::Beep(800, 350)"), timeout)
        } else {
            run(
                Command::new("canberra-gtk-play").args(["-i", "bell"]),
                timeout,
            )
        }
    }
}

#[cfg(not(windows))]
fn windows_path(path: &str) -> String {
    if let Some((drive, rest)) = path.strip_prefix("/mnt/").and_then(|p| p.split_once('/')) {
        if drive.len() == 1 && drive.as_bytes()[0].is_ascii_alphabetic() {
            return format!(
                "{}:\\{}",
                drive.to_ascii_uppercase(),
                rest.replace('/', "\\")
            );
        }
    }
    path.to_owned()
}

pub(super) fn card_theme(cfg: &Settings, env: &Environment) -> &'static str {
    if let Some(configured) = env
        .nonempty("FEISHU_CARD_THEME")
        .or_else(|| string(&cfg.value()["ui"]["theme"]))
    {
        if configured.eq_ignore_ascii_case("dark") {
            return "dark";
        }
        if configured.eq_ignore_ascii_case("light") {
            return "light";
        }
    }
    #[cfg(windows)]
    if windows::dark_theme() {
        return "dark";
    }
    if env
        .nonempty("GTK_THEME")
        .is_some_and(|theme| theme.to_ascii_lowercase().contains("dark"))
    {
        return "dark";
    }
    "light"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toast_xml_escapes_user_content_and_keeps_desktop_sound_independent() {
        let xml = toast_xml("<project> & task", "message \0 <ready>");
        assert!(xml.contains("&lt;project&gt; &amp; task"));
        assert!(xml.contains("message  &lt;ready&gt;"));
        assert!(!xml.contains('\0'));
        assert!(xml.contains("silent=\"true\""));
    }

    #[cfg(windows)]
    #[test]
    fn windows_card_preserves_content_for_cli_and_non_claude_events() {
        use notify_types::Task;
        let home = tempfile::tempdir().unwrap();
        let root = home.path();
        let env = Environment::default();
        let paths = notify_config::Paths::resolve(
            root.into(),
            root.join("ai-reminder.exe"),
            root.into(),
            &env,
            false,
        );
        let settings = Settings::save_patch(
            &paths,
            &env,
            Some(serde_json::json!({"ui": {"language": "en"}})),
        )
        .unwrap();
        let mut note = Notification {
            event_id: "test".into(),
            source: "codex".into(),
            session_id: "desktop-test".into(),
            turn_id: None,
            cwd: Some(PathBuf::from("project")),
            origin: Origin::Cli,
            timestamp: 0,
            kind: NotificationKind::Complete,
            task: Task {
                title: "Test the delivery channel".into(),
                duration_ms: Some(600_000),
                ..Task::default()
            },
        };
        let card = DesktopCard::for_windows(&note, &settings);
        assert_eq!(card.heading, "Test the delivery channel");
        assert_eq!(card.context, "Codex");
        assert_eq!(card.duration, "10m 0s");

        note.origin = Origin::Watch;
        note.kind = NotificationKind::Error;
        note.task.output = "**Something went wrong**".into();
        let card = DesktopCard::for_windows(&note, &settings);
        assert_eq!(card.heading, "Task failed");
        assert_eq!(card.context, "Codex · project");
        assert_eq!(card.result, "Something went wrong");

        note.kind = NotificationKind::Confirm;
        note.task.output = "Apply the change?".into();
        let card = DesktopCard::for_windows(&note, &settings);
        assert_eq!(card.heading, "Confirmation needed");
        assert_eq!(card.result, "Apply the change?");
    }
}
