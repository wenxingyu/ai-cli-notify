//! User-scoped service definitions. All operations target the profile's own service.
use crate::Profile;
use serde_json::{json, Value};
use std::{
    fs, io,
    path::Path,
    process::{Command, Output, Stdio},
};

#[derive(Clone, Copy)]
pub enum Action {
    Install,
    Uninstall,
    Enable,
    Disable,
    Status,
}

fn label(profile: &Profile) -> String {
    format!(
        "io.github.ai-reminder.{}",
        notify_ipc::path_key(&profile.paths.data_dir)
    )
}

fn output(program: &str, args: &[&str]) -> io::Result<Output> {
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
}

fn command(program: &str, args: &[&str]) -> io::Result<()> {
    if output(program, args)?.status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{program} service manager operation failed"
        )))
    }
}

fn path(path: &Path) -> io::Result<&str> {
    path.to_str()
        .filter(|value| !value.contains(['\r', '\n', '\0']))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "unsupported service path"))
}

#[cfg(any(windows, target_os = "macos", test))]
fn xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(any(target_os = "linux", test))]
fn systemd_quote(text: &str) -> String {
    format!(
        "\"{}\"",
        text.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%")
            .replace('$', "$$")
    )
}

#[cfg(unix)]
fn own(path: &Path, marker: &str) -> io::Result<bool> {
    let Some(bytes) = notify_storage::read(path, 65_536)? else {
        return Ok(false);
    };
    if !String::from_utf8_lossy(&bytes).contains(marker) {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "existing service definition belongs to another application",
        ));
    }
    Ok(true)
}

#[cfg(target_os = "linux")]
pub fn control(profile: &Profile, action: Action) -> io::Result<Value> {
    let id = label(profile);
    let unit = format!("{id}.service");
    let config = profile
        .env
        .nonempty("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| profile.paths.home.join(".config"));
    let file = config.join("systemd/user").join(&unit);
    let marker = format!("# AI CLI Notify managed {id}");
    let mut installed = own(&file, &marker)?;
    match action {
        Action::Install => {
            fs::create_dir_all(&profile.paths.data_dir)?;
            let contents = format!("{marker}\n[Unit]\nDescription=AI CLI Notify daemon\n[Service]\nType=simple\nExecStart={} daemon serve --data-dir {}\nWorkingDirectory={}\nRestart=on-failure\nRestartSec=2\n[Install]\nWantedBy=default.target\n", systemd_quote(path(&profile.paths.exe)?), systemd_quote(path(&profile.paths.data_dir)?), systemd_quote(path(&profile.paths.cwd)?));
            notify_storage::write(&file, contents.as_bytes())?;
            command("systemctl", &["--user", "daemon-reload"])?;
            command("systemctl", &["--user", "enable", &unit])?;
            installed = true;
        }
        Action::Uninstall if installed => {
            command("systemctl", &["--user", "disable", "--now", &unit])?;
            fs::remove_file(&file)?;
            command("systemctl", &["--user", "daemon-reload"])?;
            installed = false;
        }
        Action::Enable | Action::Disable if installed => {
            command(
                "systemctl",
                &[
                    "--user",
                    if matches!(action, Action::Enable) {
                        "enable"
                    } else {
                        "disable"
                    },
                    &unit,
                ],
            )?;
        }
        Action::Enable | Action::Disable => {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "install the daemon service first",
            ))
        }
        _ => (),
    }
    let enabled = installed
        && output("systemctl", &["--user", "is-enabled", &unit])?
            .status
            .success();
    Ok(json!({"manager":"systemd-user","service":id,"installed":installed,"autostart":enabled}))
}

#[cfg(target_os = "macos")]
pub fn control(profile: &Profile, action: Action) -> io::Result<Value> {
    let id = label(profile);
    let file = profile
        .paths
        .home
        .join("Library/LaunchAgents")
        .join(format!("{id}.plist"));
    let marker = format!("<!-- AI CLI Notify managed {id} -->");
    let domain = format!("gui/{}", unsafe { libc::geteuid() });
    let service = format!("{domain}/{id}");
    let mut installed = own(&file, &marker)?;
    let file_name = path(&file)?;
    let disabled = |text: &str| {
        text.lines().any(|line| {
            line.contains(&format!("\"{id}\""))
                && (line.contains("=> disabled") || line.contains("=> true"))
        })
    };
    match action {
        Action::Install => {
            fs::create_dir_all(&profile.paths.data_dir)?;
            crate::private::ensure(&profile.root())?;
            let contents = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
{marker}<plist version="1.0"><dict><key>Label</key><string>{id}</string>
<key>ProgramArguments</key><array><string>{}</string><string>daemon</string><string>serve</string><string>--data-dir</string><string>{}</string></array>
<key>WorkingDirectory</key><string>{}</string><key>StandardErrorPath</key><string>{}</string>
<key>RunAtLoad</key><true/><key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict><key>ThrottleInterval</key><integer>2</integer></dict></plist>"#,
                xml(path(&profile.paths.exe)?),
                xml(path(&profile.paths.data_dir)?),
                xml(path(&profile.paths.cwd)?),
                xml(path(&profile.root().join("daemon.log"))?)
            );
            if installed && output("launchctl", &["print", &service])?.status.success() {
                command("launchctl", &["bootout", &service])?;
            }
            notify_storage::write(&file, contents.as_bytes())?;
            command("launchctl", &["enable", &service])?;
            command("launchctl", &["bootstrap", &domain, file_name])?;
            installed = true;
        }
        Action::Uninstall if installed => {
            if output("launchctl", &["print", &service])?.status.success() {
                command("launchctl", &["bootout", &service])?;
            }
            fs::remove_file(&file)?;
            installed = false;
        }
        Action::Enable if installed => {
            command("launchctl", &["enable", &service])?;
            if !output("launchctl", &["print", &service])?.status.success() {
                command("launchctl", &["bootstrap", &domain, file_name])?;
            }
        }
        Action::Disable if installed => {
            command("launchctl", &["disable", &service])?;
            if output("launchctl", &["print", &service])?.status.success() {
                command("launchctl", &["bootout", &service])?;
            }
        }
        Action::Enable | Action::Disable => {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "install the daemon service first",
            ))
        }
        _ => (),
    }
    let enabled = if installed {
        let response = output("launchctl", &["print-disabled", &domain])?;
        if !response.status.success() {
            return Err(io::Error::other("launchctl could not inspect autostart"));
        }
        !disabled(&String::from_utf8_lossy(&response.stdout))
    } else {
        false
    };
    Ok(json!({"manager":"launchd-agent","service":id,"installed":installed,"autostart":enabled}))
}

#[cfg(windows)]
pub fn control(profile: &Profile, action: Action) -> io::Result<Value> {
    use std::io::Write;
    let sid = notify_ipc::user_identity()?;
    let id = format!("{}-{sid}", label(profile));
    let program = std::env::var_os("SystemRoot")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| "C:\\Windows".into())
        .join("System32/schtasks.exe");
    let program = path(&program)?;
    let marker = format!("AI CLI Notify managed {id}");
    let inspect = || -> io::Result<Option<String>> {
        let response = output(program, &["/Query", "/TN", &id, "/XML"])?;
        if !response.status.success() {
            return Ok(None);
        }
        let bytes = response
            .stdout
            .strip_prefix(&[255, 254])
            .unwrap_or(&response.stdout);
        let text = if bytes.get(1) == Some(&0) {
            String::from_utf16_lossy(
                &bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|pair| u16::from_le_bytes(*pair))
                    .collect::<Vec<_>>(),
            )
        } else {
            String::from_utf8_lossy(bytes).into_owned()
        };
        if !text.contains(&marker) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "existing scheduled task belongs to another application",
            ));
        }
        Ok(Some(text))
    };
    let exists = inspect()?.is_some();
    match action {
        Action::Install => {
            fs::create_dir_all(&profile.paths.data_dir)?;
            crate::private::ensure(&profile.root())?;
            let data = path(&profile.paths.data_dir)?;
            let closing_slashes = data.chars().rev().take_while(|c| *c == '\\').count();
            let args = format!(
                "daemon serve --data-dir \"{data}{}\"",
                "\\".repeat(closing_slashes)
            );
            let contents = format!(
                r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.3" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task"><RegistrationInfo><Description>{marker}</Description></RegistrationInfo>
<Triggers><LogonTrigger><Enabled>true</Enabled><UserId>{sid}</UserId></LogonTrigger></Triggers>
<Principals><Principal id="User"><UserId>{sid}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>
<Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><ExecutionTimeLimit>PT0S</ExecutionTimeLimit><RestartOnFailure><Interval>PT1M</Interval><Count>5</Count></RestartOnFailure><Enabled>true</Enabled></Settings>
<Actions Context="User"><Exec><Command>{}</Command><Arguments>{}</Arguments><WorkingDirectory>{}</WorkingDirectory></Exec></Actions></Task>"#,
                xml(path(&profile.paths.exe)?),
                xml(&args),
                xml(path(&profile.paths.cwd)?)
            );
            let mut temp = tempfile::NamedTempFile::new_in(profile.root())?;
            temp.write_all(&[255, 254])?;
            for unit in contents.encode_utf16() {
                temp.write_all(&unit.to_le_bytes())?;
            }
            temp.as_file().sync_all()?;
            let temp = temp.into_temp_path();
            command(
                program,
                &["/Create", "/TN", &id, "/XML", path(&temp)?, "/F"],
            )?;
        }
        Action::Uninstall if exists => {
            profile.stop()?;
            command(program, &["/Delete", "/TN", &id, "/F"])?;
        }
        Action::Enable | Action::Disable if exists => command(
            program,
            &[
                "/Change",
                "/TN",
                &id,
                if matches!(action, Action::Enable) {
                    "/ENABLE"
                } else {
                    "/DISABLE"
                },
            ],
        )?,
        Action::Enable | Action::Disable => {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "install the daemon service first",
            ))
        }
        _ => (),
    }
    let task = inspect()?;
    let enabled = task
        .as_deref()
        .and_then(|text| text.split_once("<Settings>"))
        .and_then(|(_, text)| text.split_once("</Settings>"))
        .is_some_and(|(settings, _)| !settings.contains("<Enabled>false</Enabled>"));
    Ok(
        json!({"manager":"task-scheduler","service":id,"installed":task.is_some(),"autostart":enabled}),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn service_paths_escape_manifest_syntax() {
        assert_eq!(super::xml("路径 & <app>\""), "路径 &amp; &lt;app&gt;&quot;");
        assert_eq!(
            super::systemd_quote("/home/测试 %n $USER/ai reminder"),
            "\"/home/测试 %%n $$USER/ai reminder\""
        );
    }
}
