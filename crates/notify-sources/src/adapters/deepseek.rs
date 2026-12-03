use super::{hook_completion, optional, safe_dirs, sha, str_at, text};
use crate::adapter::{hook_event, is_executable, quote, require_object, Platform};
use crate::{
    config, Configuration, Error, Event, HookCall, HookEvent, HookStatus, InstallContext, Origin,
    Result, SourceAdapter, SourceId,
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub(crate) struct Deepseek;
const ID: SourceId = SourceId::Deepseek;
const PACKAGE: &str = "ai-cli-complete-notify-deepseek-plugin";
const SOURCE: &str = include_str!("../bridges/deepseek.js");
const PATCH: &str = "# ai-cli-complete-notify:deepseek-plugin:v1\n- insert:\n    - id: ai-cli-complete-notify-deepseek\n      name: ai-cli-complete-notify-deepseek-plugin\n";
const FILES: [&str; 3] = ["index.js", "cordis.patch.yml", "package.json"];

impl SourceAdapter for Deepseek {
    fn source_id(&self) -> SourceId {
        ID
    }
    fn settings_path(&self, ctx: &InstallContext) -> PathBuf {
        directory(ctx).join("index.js")
    }
    fn executables(&self) -> &[&str] {
        &["dsh"]
    }
    fn detect_installation(&self, ctx: &InstallContext) -> Result<crate::Installation> {
        let settings_path = self.settings_path(ctx);
        let executable_path = desktop_binary(ctx)
            .or_else(|| crate::adapter::find_executable(self.executables(), ctx.platform));
        Ok(crate::Installation {
            detected: executable_path.is_some() || settings_path.is_file(),
            executable_path,
            settings_path,
        })
    }
    fn read_configuration(&self, ctx: &InstallContext) -> Result<Configuration> {
        let mut files = Vec::new();
        for name in FILES {
            let path = directory(ctx).join(name);
            if config::read(&path)?.is_some() {
                files.push(path);
            }
        }
        Ok(if files.is_empty() {
            Configuration::Missing
        } else {
            Configuration::Bundle(files)
        })
    }
    fn install_hooks(&self, ctx: &InstallContext) -> Result<HookStatus> {
        let dir = directory(ctx);
        safe_dirs(&dir.join("index.js"), 1)?;
        std::fs::create_dir_all(&dir)?;
        let cmd = json!({"command":ctx.program()?, "args":ctx.arguments(ID, &[])?});
        let contents = [
            SOURCE
                .replace("__NOTIFY_COMMAND__", &serde_json::to_string(&cmd)?)
                .into_bytes(),
            PATCH.as_bytes().to_vec(),
            config::encode(&manifest())?,
        ];
        bundle_edit(&dir, Some(contents), ctx)?;
        self.hook_status(ctx)
    }
    fn uninstall_hooks(&self, ctx: &InstallContext) -> Result<HookStatus> {
        let dir = directory(ctx);
        safe_dirs(&dir.join("index.js"), 1)?;
        if ctx.platform == Platform::Macos && registration(ctx).0 != Some(false) {
            return Err(Error::Conflict("DeepSeek Desktop registration is active or unverified; remove it from the profile first".into()));
        }
        if dir.exists() {
            bundle_edit(&dir, None, ctx)?;
        }
        self.hook_status(ctx)
    }
    fn hook_status(&self, ctx: &InstallContext) -> Result<HookStatus> {
        let path = self.settings_path(ctx);
        safe_dirs(&path, 1)?;
        let installed = FILES.into_iter().all(|name| {
            config::read(&directory(ctx).join(name))
                .is_ok_and(|raw| raw.is_some_and(|bytes| owned(name, &bytes, ctx)))
        });
        let mut status = HookStatus::new(path, installed);
        let (registered, reason) = if ctx.platform == Platform::Macos {
            registration(ctx)
        } else {
            (None, "unsupported_platform")
        };
        let desktop = desktop_binary(ctx);
        let available = desktop.is_some()
            && !matches!(
                reason,
                "desktop_profile_uninitialized" | "desktop_profile_invalid"
            );
        status.details = Some(json!({
            "pluginDir": directory(ctx), "requiresManualInstall": true,
            "installCommand": install_command(ctx)?,
            "removeCommand": format!("dsh plugin --profile YOUR_PROFILE remove {PACKAGE}"),
            "instructions": "Install the generated bundle in the selected Harness profile. Remove the profile registration before deleting local files.",
            "desktop":{"available":available,"registered":registered,"activation":"unknown",
                "errorCode":if reason.is_empty(){None}else{Some(reason)},"dshPath":desktop,"profilePath":profile(ctx)}
        }));
        Ok(status)
    }
    fn preview_hooks(&self, ctx: &InstallContext) -> Result<String> {
        Ok(format!(
            "{}\ndsh plugin --profile YOUR_PROFILE remove {PACKAGE}",
            install_command(ctx)?
        ))
    }
    fn parse_hook_event(&self, call: HookCall) -> Result<Option<HookEvent>> {
        require_object(&call)?;
        let v = &call.json;
        if v["hook_event_name"] != "TurnEnd"
            || v["reason"] != "completed"
            || str_at(v, &["session_id"]).is_empty()
            || str_at(v, &["cwd"]).is_empty()
            || v["turn_id"].as_u64().is_none()
            || duration(v).is_none()
        {
            return Ok(None);
        }
        Ok(hook_event(ID, call, "TurnEnd"))
    }
    fn normalize_event(&self, hook: HookEvent, _ctx: &InstallContext) -> Result<Option<Event>> {
        let v = &hook.call.json;
        let Some(turn) = v["turn_id"].as_u64() else {
            return Ok(None);
        };
        let session = str_at(v, &["session_id"]);
        let mut event = hook_completion(ID, v, hook.call.now.0, text(&v["last_assistant_message"]));
        event.origin = Origin::Plugin;
        event.turn_id = optional(&turn.to_string());
        event.duration_ms = duration(v);
        event.user_text = text(&v["user_prompt"]);
        event
            .task
            .get_or_insert_with(|| "DeepSeek Harness 完成".into());
        let hash = sha(serde_json::to_vec(&json!([session, turn]))?);
        event.dedupe_key = Some(format!("deepseek-complete:{hash}"));
        Ok(Some(event))
    }
}

fn duration(v: &Value) -> Option<u64> {
    v["completed_at"]
        .as_u64()?
        .checked_sub(v["started_at"].as_u64()?)
}

fn directory(ctx: &InstallContext) -> PathBuf {
    ctx.data_dir.join("deepseek-plugin")
}

fn install_command(ctx: &InstallContext) -> Result<String> {
    Ok(format!(
        "dsh plugin --profile YOUR_PROFILE add {}",
        quote(&directory(ctx).to_string_lossy(), ctx.platform)?
    ))
}

fn manifest() -> Value {
    json!({
        "name":PACKAGE, "version":"1.0.0", "type":"module", "main":"index.js",
        "files":["index.js","cordis.patch.yml"], "aiCliCompleteNotify":"deepseek-plugin:v1",
        "dsh":{"bundle":{"patch":"./cordis.patch.yml"}}
    })
}

fn owned(name: &str, bytes: &[u8], ctx: &InstallContext) -> bool {
    match name {
        "package.json" => config::decode(bytes).is_ok_and(|v| v == manifest()),
        "cordis.patch.yml" => {
            std::str::from_utf8(bytes).is_ok_and(|yaml| yaml.replace("\r\n", "\n") == PATCH)
        }
        "index.js" => {
            let template = SOURCE.replace("\r\n", "\n");
            let (prefix, suffix) = template.split_once("__NOTIFY_COMMAND__").unwrap();
            std::str::from_utf8(bytes).is_ok_and(|script| {
                let script = script.replace("\r\n", "\n");
                script
                    .strip_prefix(prefix)
                    .and_then(|body| body.strip_suffix(suffix))
                    .and_then(|command| serde_json::from_str::<Value>(command).ok())
                    .is_some_and(|argv| {
                        argv.as_object().is_some_and(|fields| fields.len() == 2)
                            && super::owned_process(&argv, ID, ctx)
                    })
            })
        }
        _ => false,
    }
}

fn bundle_edit(dir: &Path, desired: Option<[Vec<u8>; 3]>, ctx: &InstallContext) -> Result<()> {
    let _lock = config::lock(&dir.join(".bundle.notify.lock"))?;
    // Leave the whole bundle intact when any member contains unmanaged changes.
    for name in FILES {
        if config::read(&dir.join(name))?.is_some_and(|bytes| !owned(name, &bytes, ctx)) {
            return Err(Error::Conflict(format!(
                "foreign DeepSeek bundle file: {name}"
            )));
        }
    }
    for (index, name) in FILES.into_iter().enumerate() {
        config::edit(&dir.join(name), desired.is_some(), |before| {
            if before.is_some_and(|bytes| !owned(name, bytes, ctx)) {
                return Err(Error::Conflict(format!(
                    "foreign DeepSeek bundle file: {name}"
                )));
            }
            Ok(desired.as_ref().map(|parts| parts[index].clone()))
        })?;
    }
    Ok(())
}

fn profile(ctx: &InstallContext) -> PathBuf {
    let configured = ctx.root("DSH_HOME", ".dsh");
    let path = configured.to_string_lossy();
    let root = if path == "~" {
        ctx.home.clone()
    } else if let Some(tail) = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
        ctx.home.join(tail)
    } else {
        configured
    };
    root.join("profiles/desktop")
}

fn registration(ctx: &InstallContext) -> (Option<bool>, &'static str) {
    let profile = profile(ctx);
    let busy = ["package.json.lock", "lock", ".plugin-manager/run.json"]
        .iter()
        .any(|p| std::fs::symlink_metadata(profile.join(p)).is_ok());
    let target = profile.join("node_modules").join(PACKAGE);
    let manifest = match config::read_json(&profile.join("package.json")) {
        Ok(Some(v)) => v,
        Ok(None) if !busy && std::fs::symlink_metadata(&target).is_err() => {
            return (Some(false), "desktop_profile_uninitialized")
        }
        _ => return (None, "desktop_profile_invalid"),
    };
    let Some(bundles) = manifest["dsh"]["profile"]["bundles"]
        .as_array()
        .filter(|v| v.iter().all(Value::is_string))
    else {
        return (None, "desktop_profile_invalid");
    };
    if manifest.get("dependencies").is_some_and(|v| !v.is_object()) {
        return (None, "desktop_profile_invalid");
    }
    let dependency = manifest["dependencies"].get(PACKAGE);
    let selected = bundles.iter().any(|name| name == PACKAGE);
    if dependency.is_none() && !selected && !busy {
        return (Some(false), "");
    }
    if dependency.is_some_and(Value::is_string)
        && selected
        && target
            .canonicalize()
            .ok()
            .zip(directory(ctx).canonicalize().ok())
            .is_some_and(|(a, b)| a == b)
    {
        return (Some(true), "");
    }
    (None, "desktop_registration_mismatch")
}

fn desktop_binary(ctx: &InstallContext) -> Option<PathBuf> {
    if ctx.platform != Platform::Macos {
        return None;
    }
    [
        PathBuf::from("/Applications/DeepSeek Harness.app"),
        ctx.home.join("Applications/DeepSeek Harness.app"),
    ]
    .into_iter()
    .find_map(|app| {
        let binary = app.join("Contents/Resources/runtime/cli/bin/dsh");
        (is_executable(&binary) && is_executable(&app.join("Contents/MacOS/DeepSeek Harness")))
            .then_some(binary)
    })
}

pub fn mount(ctx: &InstallContext) -> Result<HookStatus> {
    if ctx.platform != Platform::Macos {
        return Err(Error::Invalid(
            "DeepSeek Desktop mount is available on macOS".into(),
        ));
    }
    let binary = desktop_binary(ctx).ok_or_else(|| Error::Invalid("desktop_not_found".into()))?;
    if matches!(
        registration(ctx).1,
        "desktop_profile_uninitialized" | "desktop_profile_invalid"
    ) {
        return Err(Error::Conflict(registration(ctx).1.into()));
    }
    let mut command = std::process::Command::new("/bin/ps");
    let processes = crate::config::run_bounded(command.args(["-axo", "pid=,comm="]), 2)?;
    if !processes.status.success() {
        return Err(Error::Conflict("desktop_process_check_failed".into()));
    }
    if String::from_utf8_lossy(&processes.stdout)
        .lines()
        .any(|line| line.contains("/DeepSeek Harness.app/Contents/"))
    {
        return Err(Error::Conflict("desktop_running".into()));
    }
    Deepseek.install_hooks(ctx)?;
    let mut command = std::process::Command::new(binary);
    let dir = directory(ctx);
    let profile = profile(ctx);
    let dsh_home = profile
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| Error::Invalid("invalid DSH_HOME".into()))?;
    let result = config::run_bounded(
        command
            .args(["plugin", "--profile", "desktop", "add"])
            .arg(&dir)
            .current_dir(&dir)
            .env("DSH_HOME", dsh_home),
        30,
    )?;
    if !result.status.success() {
        return Err(Error::Conflict("desktop_install_failed".into()));
    }
    if registration(ctx).0 != Some(true) {
        return Err(Error::Conflict("desktop_registration_mismatch".into()));
    }
    Deepseek.hook_status(ctx)
}
