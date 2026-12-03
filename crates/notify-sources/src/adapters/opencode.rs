use super::{hook_completion, str_at, task_error, text};
use crate::adapter::{hook_event, owned_argv, require_object};
use crate::{
    config, Configuration, Error, Event, HookCall, HookEvent, HookStatus, InstallContext, Origin,
    Result, SourceAdapter, SourceId,
};
use std::path::PathBuf;

pub(crate) struct Opencode;
const ID: SourceId = SourceId::Opencode;
const PREFIX: &str = "// ai-cli-complete-notify:opencode-plugin";
const TEMPLATE: &str = include_str!("../bridges/opencode.js");

fn managed(bytes: &[u8], ctx: &InstallContext) -> bool {
    let Ok(source) = std::str::from_utf8(bytes) else {
        return false;
    };
    let source = source.replace("\r\n", "\n");
    let Some(fragment) = source
        .strip_prefix(PREFIX)
        .and_then(|s| s.strip_prefix("\nconst NOTIFY_CMD = "))
    else {
        return false;
    };
    let Some((args, tail)) = fragment.split_once(";\nconst DEDUPE_MS") else {
        return false;
    };
    let Ok(argv) = serde_json::from_str::<Vec<String>>(args) else {
        return false;
    };
    owned_argv(&argv, ID, ctx)
        && TEMPLATE
            .replace("\r\n", "\n")
            .split_once(";\nconst DEDUPE_MS")
            .is_some_and(|(_, expected)| tail == expected)
}

impl SourceAdapter for Opencode {
    fn source_id(&self) -> SourceId {
        ID
    }
    fn settings_path(&self, ctx: &InstallContext) -> PathBuf {
        ctx.root("OPENCODE_CONFIG_DIR", ".config/opencode")
            .join("plugins/ai-cli-complete-notify.js")
    }
    fn executables(&self) -> &[&str] {
        &["opencode"]
    }
    fn read_configuration(&self, ctx: &InstallContext) -> Result<Configuration> {
        config::read(&self.settings_path(ctx))?
            .map(|raw| {
                String::from_utf8(raw)
                    .map(Configuration::Text)
                    .map_err(|_| Error::Invalid("OpenCode plugin is not UTF-8".into()))
            })
            .transpose()
            .map(|configuration| configuration.unwrap_or(Configuration::Missing))
    }
    fn install_hooks(&self, ctx: &InstallContext) -> Result<HookStatus> {
        let path = self.settings_path(ctx);
        let desired = self.preview_hooks(ctx)?.into_bytes();
        config::edit(&path, true, |before| {
            if before.is_some_and(|bytes| !managed(bytes, ctx)) {
                return Err(Error::Conflict(
                    "OpenCode plugin contains unmanaged content".into(),
                ));
            }
            Ok(Some(desired))
        })?;
        self.hook_status(ctx)
    }
    fn uninstall_hooks(&self, ctx: &InstallContext) -> Result<HookStatus> {
        let path = self.settings_path(ctx);
        config::edit(&path, false, |before| {
            if before.is_some_and(|bytes| !managed(bytes, ctx)) {
                return Err(Error::Conflict(
                    "OpenCode plugin contains unmanaged content".into(),
                ));
            }
            Ok(None)
        })?;
        self.hook_status(ctx)
    }
    fn hook_status(&self, ctx: &InstallContext) -> Result<HookStatus> {
        let path = self.settings_path(ctx);
        let installed = config::read(&path)?.is_some_and(|bytes| managed(&bytes, ctx));
        Ok(HookStatus::new(path, installed))
    }
    fn preview_hooks(&self, ctx: &InstallContext) -> Result<String> {
        let mut argv = vec![ctx.program()?];
        argv.extend(ctx.arguments(ID, &["--force"])?);
        Ok(TEMPLATE
            .replace("\r\n", "\n")
            .replace("__NOTIFY_ARGV__", &serde_json::to_string(&argv)?))
    }
    fn parse_hook_event(&self, call: HookCall) -> Result<Option<HookEvent>> {
        plugin_event(ID, "opencode-plugin", call)
    }
    fn normalize_event(&self, event: HookEvent, _ctx: &InstallContext) -> Result<Option<Event>> {
        Ok(Some(plugin_completion(ID, "OpenCode", event)))
    }
}

pub(super) fn plugin_event(
    source: SourceId,
    marker: &str,
    call: HookCall,
) -> Result<Option<HookEvent>> {
    require_object(&call)?;
    if call.json["hook_source"] != marker {
        return Ok(None);
    }
    let name = str_at(&call.json, &["hook_event_name"]);
    if !matches!(name, "session.status" | "session.idle" | "session.error") {
        return Ok(None);
    }
    if name == "session.status" {
        let status = call
            .json
            .get("status")
            .or_else(|| call.json["properties"].get("status"));
        if status.is_some_and(|s| s != "idle" && s["type"] != "idle") {
            return Ok(None);
        }
    }
    let name = name.to_owned();
    Ok(hook_event(source, call, &name))
}

pub(super) fn plugin_completion(id: SourceId, label: &str, event: HookEvent) -> Event {
    let value = &event.call.json;
    let output = ["output_content", "assistant_message", "error_message"]
        .iter()
        .map(|key| text(&value[*key]))
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    let mut result = hook_completion(id, value, event.call.now.0, output);
    result.origin = Origin::Plugin;
    if event.name == "session.error" {
        task_error(&mut result, label);
    } else {
        result.task.get_or_insert_with(|| format!("{label} 完成"));
    }
    result
}
