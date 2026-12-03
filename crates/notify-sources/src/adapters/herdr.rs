use super::opencode::{plugin_completion, plugin_event};
use crate::adapter::{find_executable, is_executable, quote, Platform};
use crate::{
    config, Configuration, Error, Event, HookCall, HookEvent, HookStatus, InstallContext, Result,
    SourceAdapter, SourceId,
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;

pub(crate) struct Herdr;
const ID: SourceId = SourceId::Herdr;
const PLUGIN_ID: &str = "8liang.herdr-ai-notify";
const REPO: &str = "8liang/herdr-ai-notify";
const BRIDGE: &str = "ai-cli-complete-notify-bridge";
const MARKER: &str = "# ai-cli-complete-notify:herdr-bridge";

impl SourceAdapter for Herdr {
    fn source_id(&self) -> SourceId {
        ID
    }
    fn settings_path(&self, ctx: &InstallContext) -> PathBuf {
        ctx.root("HERDR_CONFIG_DIR", ".config/herdr")
            .join("plugins/config")
            .join(PLUGIN_ID)
            .join("config.env")
    }
    fn executables(&self) -> &[&str] {
        &["herdr"]
    }
    fn detect_installation(&self, ctx: &InstallContext) -> Result<crate::Installation> {
        let settings_path = self.settings_path(ctx);
        let executable = binary(ctx);
        let executable_path = is_executable(&executable).then_some(executable);
        Ok(crate::Installation {
            detected: executable_path.is_some() || settings_path.is_file(),
            executable_path,
            settings_path,
        })
    }
    fn read_configuration(&self, ctx: &InstallContext) -> Result<Configuration> {
        let path = plugin_dir(ctx)
            .map(|dir| dir.join("config.env"))
            .unwrap_or_else(|_| self.settings_path(ctx));
        let bytes = config::read(&path)?;
        bytes.map_or(Ok(Configuration::Missing), |bytes| {
            String::from_utf8(bytes)
                .map(Configuration::Text)
                .map_err(|_| Error::Invalid("Herdr config.env is not UTF-8".into()))
        })
    }
    fn install_hooks(&self, ctx: &InstallContext) -> Result<HookStatus> {
        let _lock = registration_lock(ctx)?;
        let existing = plugin(ctx)?;
        if existing.is_none() {
            run(ctx, &["plugin", "install", REPO, "--yes"], 60)?;
            config::edit_json(&receipt(ctx), true, |root| {
                root["installedByNotify"] = json!(true);
                Ok(())
            })?;
        }
        let dir = plugin_dir(ctx)?;
        write_bridge(&dir, ctx)?;
        if plugin(ctx)?.is_none_or(|entry| entry["enabled"] != true) {
            run(ctx, &["plugin", "enable", PLUGIN_ID], 60)?;
        }
        self.hook_status(ctx)
    }
    fn uninstall_hooks(&self, ctx: &InstallContext) -> Result<HookStatus> {
        let _lock = registration_lock(ctx)?;
        if plugin(ctx)?.is_none() {
            return self.hook_status(ctx);
        }
        let dir = plugin_dir(ctx)?;
        let path = dir.join(BRIDGE);
        let Some(bytes) = config::read(&path)? else {
            return self.hook_status(ctx);
        };
        if !owned_bridge(&bytes, ctx) {
            return Err(Error::Conflict(
                "Herdr bridge contains unmanaged content".into(),
            ));
        }
        let receipt = receipt(ctx);
        let registered_here = config::read_json(&receipt)?
            .is_some_and(|root| root["installedByNotify"] == true)
            || !bytes.starts_with(format!("#!/bin/sh\n{MARKER}").as_bytes());
        let env = dir.join("config.env");
        let original = config::read(&env)?;
        let assignment = assignment(&path)?;
        let next = without_assignment(original.as_deref(), &assignment)?;
        // A plugin already on the machine may be used by other tools. Disconnect only our bridge.
        // Keep a self-installed plugin registered if its configuration contains other settings.
        if registered_here
            && next
                .as_ref()
                .is_none_or(|bytes| bytes.iter().all(u8::is_ascii_whitespace))
        {
            run(ctx, &["plugin", "uninstall", REPO], 60)?;
            config::edit(&receipt, false, |_| Ok(None))?;
        }
        config::edit(&env, false, |before| {
            without_assignment(before, &assignment)
        })?;
        config::edit(&path, false, |before| {
            if before.is_some_and(|current| !owned_bridge(current, ctx)) {
                return Err(Error::Conflict(
                    "Herdr bridge changed before removal".into(),
                ));
            }
            Ok(None)
        })?;
        self.hook_status(ctx)
    }
    fn hook_status(&self, ctx: &InstallContext) -> Result<HookStatus> {
        let binary = binary(ctx);
        let listed = plugin(ctx);
        let found = listed.as_ref().ok().and_then(Option::as_ref);
        let dir = found.and_then(|_| plugin_dir(ctx).ok());
        let default_path = self.settings_path(ctx);
        let path = dir
            .as_ref()
            .map(|dir| dir.join("config.env"))
            .unwrap_or(default_path);
        let configured = dir.is_some_and(|dir| {
            let bridge_path = dir.join(BRIDGE);
            let bridge = bridge(ctx).ok();
            config::read(&bridge_path).ok().flatten() == bridge.map(String::into_bytes)
                && assignment(&bridge_path).is_ok_and(|line| {
                    config::read(&path).ok().flatten().is_some_and(|bytes| {
                        String::from_utf8_lossy(&bytes)
                            .lines()
                            .any(|candidate| candidate == line)
                    })
                })
        });
        let mut status = HookStatus::new(path, found.is_some());
        status.details = Some(
            json!({"available":listed.is_ok(),"installed":found.is_some(),"configured":configured,
            "enabled":found.is_some_and(|v| v["enabled"] == true),"herdrBin":binary,"plugin":found,
            "dependencies":{"bash":find_executable(&["bash"],ctx.platform).is_some(),
                "python3":find_executable(&["python3"],ctx.platform).is_some()},
            "error":listed.as_ref().err().map(ToString::to_string)}),
        );
        Ok(status)
    }
    fn preview_hooks(&self, ctx: &InstallContext) -> Result<String> {
        let path = self.settings_path(ctx).with_file_name(BRIDGE);
        Ok(format!("herdr plugin install {REPO} --yes\nherdr plugin config-dir {PLUGIN_ID}\nherdr plugin enable {PLUGIN_ID}\n\n{}\n{}",
            assignment(&path)?, bridge(ctx)?))
    }
    fn parse_hook_event(&self, call: HookCall) -> Result<Option<HookEvent>> {
        plugin_event(ID, "herdr-plugin", call)
    }
    fn normalize_event(&self, event: HookEvent, _ctx: &InstallContext) -> Result<Option<Event>> {
        Ok(Some(plugin_completion(ID, "Herdr", event)))
    }
}

fn registration_lock(ctx: &InstallContext) -> Result<std::fs::File> {
    std::fs::create_dir_all(&ctx.data_dir)?;
    config::lock(&ctx.data_dir.join(".notify-herdr-registration.lock"))
}

fn receipt(ctx: &InstallContext) -> PathBuf {
    ctx.data_dir.join("herdr-plugin-registration.json")
}

fn binary(ctx: &InstallContext) -> PathBuf {
    if let Some(path) = ctx.overrides.get("HERDR_BIN_PATH") {
        return path.clone();
    }
    if let Some(path) = find_executable(&["herdr"], ctx.platform) {
        return path;
    }
    if ctx.platform == Platform::Macos {
        for path in [
            ctx.home.join(".local/bin/herdr"),
            "/opt/homebrew/bin/herdr".into(),
            "/usr/local/bin/herdr".into(),
        ] {
            if is_executable(&path) {
                return path;
            }
        }
    }
    if ctx.platform == Platform::Windows {
        "herdr.exe".into()
    } else {
        "herdr".into()
    }
}

fn run(ctx: &InstallContext, args: &[&str], timeout: u64) -> Result<Vec<u8>> {
    let result = config::run_bounded(Command::new(binary(ctx)).args(args), timeout)?;
    if !result.status.success() {
        let mut detail = result.stderr;
        if detail.is_empty() {
            detail = result.stdout;
        }
        let text = String::from_utf8_lossy(&detail);
        let text: String = text.chars().take(1000).collect();
        return Err(Error::Conflict(format!(
            "Herdr {}: {}",
            args[1],
            text.trim()
        )));
    }
    Ok(result.stdout)
}

fn plugin(ctx: &InstallContext) -> Result<Option<Value>> {
    let output = run(ctx, &["plugin", "list", "--json"], 5)?;
    let value: Value = serde_json::from_slice(&output)?;
    let content = value.get("result").unwrap_or(&value);
    let list = content["plugins"]
        .as_array()
        .ok_or_else(|| Error::Invalid("invalid Herdr plugin list".into()))?;
    Ok(list
        .iter()
        .find(|entry| entry["plugin_id"] == PLUGIN_ID)
        .cloned())
}

fn plugin_dir(ctx: &InstallContext) -> Result<PathBuf> {
    let output = run(ctx, &["plugin", "config-dir", PLUGIN_ID], 5)?;
    let raw = std::str::from_utf8(&output)
        .map_err(|_| Error::Invalid("invalid Herdr config-dir".into()))?;
    let path = PathBuf::from(raw.trim_end_matches(['\r', '\n']));
    if !path.is_absolute() {
        return Err(Error::Invalid(
            "Herdr returned a relative config directory".into(),
        ));
    }
    Ok(path)
}

fn assignment(path: &Path) -> Result<String> {
    Ok(format!(
        "AI_REMINDER_PATH={}",
        quote(&crate::adapter::path_string(path)?, Platform::Linux)?
    ))
}

fn assignment_line(line: &str) -> bool {
    let line = line.trim_start();
    let line = line.strip_prefix("export ").unwrap_or(line).trim_start();
    line.split_once('=')
        .is_some_and(|(key, _)| key.trim() == "AI_REMINDER_PATH")
}

fn without_assignment(before: Option<&[u8]>, owned: &str) -> Result<Option<Vec<u8>>> {
    let Some(bytes) = before else {
        return Ok(None);
    };
    let text = std::str::from_utf8(bytes)
        .map_err(|_| Error::Invalid("Herdr config.env is not UTF-8".into()))?;
    Ok(Some(
        text.split_inclusive('\n')
            .filter(|line| {
                let trimmed = line.trim_end_matches(['\r', '\n']).trim_start();
                let candidate = trimmed
                    .strip_prefix("export ")
                    .unwrap_or(trimmed)
                    .trim_start();
                candidate != owned
            })
            .collect::<String>()
            .into_bytes(),
    ))
}

fn bridge(ctx: &InstallContext) -> Result<String> {
    let executable = quote(&ctx.program()?, Platform::Linux)?;
    let data = quote(
        &crate::adapter::path_string(&ctx.data_dir)?,
        Platform::Linux,
    )?;
    let daemon = if let crate::Transport::Daemon(path) = &ctx.transport {
        format!(
            " --daemon-endpoint {}",
            quote(&crate::adapter::path_string(path)?, Platform::Linux)?
        )
    } else {
        String::new()
    };
    Ok(format!("#!/bin/sh\n{MARKER}\nset -eu\nunset AI_CLI_COMPLETE_NOTIFY_DESKTOP_STDOUT\nexec {executable} \"$@\" --data-dir {data}{daemon}\n"))
}

fn owned_bridge(bytes: &[u8], ctx: &InstallContext) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let mut lines = text.lines();
    if lines.next() != Some("#!/bin/sh") {
        return false;
    }
    let step = lines.next();
    let generated = step == Some(MARKER);
    if (if generated { lines.next() } else { step }) != Some("set -eu")
        || lines.next() != Some("unset AI_CLI_COMPLETE_NOTIFY_DESKTOP_STDOUT")
    {
        return false;
    }
    let Some(line) = lines.next() else {
        return false;
    };
    let line = if line == "export AI_CLI_COMPLETE_NOTIFY_PACKAGED=1" {
        lines.next().unwrap_or("")
    } else {
        line
    };
    let Some((head, tail)) = line
        .strip_prefix("exec ")
        .and_then(|line| line.split_once(" \"$@\""))
    else {
        return false;
    };
    if lines.next().is_some() {
        return false;
    }
    let mut head = match crate::adapter::split_command(head) {
        Some(argv) => argv,
        None => return false,
    };
    let tail = match crate::adapter::split_command(tail) {
        Some(argv) => argv,
        None => return false,
    };
    if generated && tail.first().map(String::as_str) != Some("--data-dir")
        || !generated && !tail.is_empty()
    {
        return false;
    }
    head.extend(
        ["notify", "--source", "herdr", "--from-hook"]
            .into_iter()
            .map(String::from),
    );
    head.extend(tail);
    crate::adapter::owned_argv(&head, ID, ctx)
}

fn write_bridge(dir: &Path, ctx: &InstallContext) -> Result<()> {
    let path = dir.join(BRIDGE);
    let env = dir.join("config.env");
    let assignment = assignment(&path)?;
    let desired = bridge(ctx)?.into_bytes();
    super::safe_dirs(&path, 1)?;
    std::fs::create_dir_all(dir)?;
    let _lock = config::lock(&dir.join(".notify-herdr.lock"))?;
    let old_bridge = config::read(&path)?;
    if old_bridge
        .as_ref()
        .is_some_and(|bytes| !owned_bridge(bytes, ctx))
    {
        return Err(Error::Conflict(
            "Herdr bridge contains unmanaged content".into(),
        ));
    }
    let old_env = config::read(&env)?;
    let current = std::str::from_utf8(old_env.as_deref().unwrap_or_default())
        .map_err(|_| Error::Invalid("Herdr config.env is not UTF-8".into()))?;
    if current.lines().any(|line| {
        assignment_line(line) && {
            let line = line.trim_start();
            line.strip_prefix("export ").unwrap_or(line).trim_start() != assignment
        }
    }) {
        return Err(Error::Conflict(
            "Herdr AI_REMINDER_PATH already points to an unmanaged application".into(),
        ));
    }
    config::edit(&path, true, |_| Ok(Some(desired)))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))?;
    }
    if !current.lines().any(assignment_line) {
        let separator = if current.is_empty() || current.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        config::edit(&env, true, |before| {
            if before != old_env.as_deref() {
                return Err(Error::Conflict(
                    "Herdr config.env changed during install".into(),
                ));
            }
            Ok(Some(
                format!("{current}{separator}{assignment}\n").into_bytes(),
            ))
        })?;
    }
    Ok(())
}
