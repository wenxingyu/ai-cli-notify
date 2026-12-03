use notify_config::{number, string, truthy, Environment, Settings};
use notify_types::Notification;
use std::process::{Command, Stdio};

pub(super) fn available(env: &Environment) -> bool {
    cfg!(any(windows, target_os = "macos")) || wsl(env)
}
fn wsl(env: &Environment) -> bool {
    cfg!(target_os = "linux") && env.first(&["WSL_INTEROP", "WSL_DISTRO_NAME"]).is_some()
}

pub(super) fn send(
    channel: &str,
    settings: &Settings,
    env: &Environment,
    note: &Notification,
    bridge: bool,
) -> Result<(), String> {
    match channel {
        "desktop" => desktop(settings, env, note, bridge),
        "sound" => sound(settings, env, &note.task.title),
        _ => Err("unknown platform channel".into()),
    }
}

fn run(command: &mut Command) -> Result<(), String> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|_| "unable to start platform notifier".to_owned())
        .and_then(|status| {
            if status.success() {
                Ok(())
            } else {
                Err("platform notification failed".into())
            }
        })
}
fn powershell(env: &Environment, script: &str) -> Command {
    let exec = if wsl(env) {
        "powershell.exe"
    } else {
        "powershell"
    };
    let mut command = Command::new(exec);
    command.args(["-NoProfile", "-NonInteractive", "-Command", script]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    command
}
fn desktop(
    settings: &Settings,
    env: &Environment,
    note: &Notification,
    bridge: bool,
) -> Result<(), String> {
    let title = &note.task.title;
    let body: String = note.task.output.chars().take(160).collect();
    if cfg!(target_os = "macos") {
        if bridge && env.get("AI_CLI_COMPLETE_NOTIFY_DESKTOP_STDOUT") == Some("1") {
            println!(
                "__AI_CLI_COMPLETE_NOTIFY_DESKTOP__{}",
                serde_json::json!({"title":title,"body":body})
            );
            return Ok(());
        }
        return run(Command::new("osascript").args(["-e",
            "on run argv\ndisplay notification (item 2 of argv) with title (item 1 of argv)\nend run",
            "--", title, &body]));
    }
    let timeout = number(&settings.value()["channels"]["desktop"]["balloonMs"])
        .unwrap_or(3000.0)
        .clamp(500.0, 12_000.0) as u64;
    let script = r#"
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
$icon = New-Object System.Windows.Forms.NotifyIcon
try {
  $icon.Icon = [System.Drawing.SystemIcons]::Information
  $icon.Visible = $true
  $icon.BalloonTipTitle = $env:NOTIFY_CLI_TITLE
  $icon.BalloonTipText = $env:NOTIFY_CLI_BODY
  $icon.ShowBalloonTip([int]$env:NOTIFY_CLI_BALLOON_MS)
  Start-Sleep -Milliseconds ([int]$env:NOTIFY_CLI_BALLOON_MS)
} finally { $icon.Dispose() }
"#;
    run(powershell(env, script)
        .env("NOTIFY_CLI_TITLE", title)
        .env(
            "NOTIFY_CLI_BODY",
            if body.is_empty() { "AI CLI" } else { &body },
        )
        .env("NOTIFY_CLI_BALLOON_MS", timeout.to_string()))
}
fn sound(settings: &Settings, env: &Environment, title: &str) -> Result<(), String> {
    let cfg = &settings.value()["channels"]["sound"];
    let custom = truthy(&cfg["useCustom"])
        .then(|| string(&cfg["customPath"]))
        .flatten();
    if let Some(path) = custom {
        if cfg!(target_os = "macos") {
            return run(Command::new("afplay").arg(path));
        }
        let path = if wsl(env) {
            windows_path(path)
        } else {
            path.to_owned()
        };
        return run(powershell(
            env,
            "(New-Object Media.SoundPlayer $env:NOTIFY_CLI_SOUND).PlaySync()",
        )
        .env("NOTIFY_CLI_SOUND", path));
    }
    let tts = truthy(&cfg["tts"]);
    let fallback = truthy(&cfg["fallbackBeep"]);
    if tts {
        let result = if cfg!(target_os = "macos") {
            run(Command::new("say").args(["--", title]))
        } else {
            run(powershell(env, "Add-Type -AssemblyName System.Speech; (New-Object System.Speech.Synthesis.SpeechSynthesizer).Speak($env:NOTIFY_CLI_TITLE)").env("NOTIFY_CLI_TITLE",title))
        };
        if result.is_ok() || !fallback {
            return result;
        }
    }
    if fallback {
        if cfg!(target_os = "macos") {
            return run(Command::new("osascript").args(["-e", "beep 1"]));
        }
        return run(&mut powershell(env, "[Console]::Beep(800, 350)"));
    }
    Err("sound mode disabled".into())
}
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
