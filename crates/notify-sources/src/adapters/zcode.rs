use super::{
    apply_event_blocks, find_in_blocks, hook_completion, key, modify_timing, optional,
    owned_command, owned_process, path_at, str_at, text,
};
use crate::adapter::{hook_event, pretty, require_object};
use crate::{
    config, Event, EventKind, HookCall, HookEvent, HookStatus, InstallContext, Result,
    SourceAdapter, SourceId,
};
use serde_json::{json, Value};
use std::path::PathBuf;

pub(crate) struct Zcode;
const ID: SourceId = SourceId::Zcode;
const NAMES: [&str; 2] = ["UserPromptSubmit", "Stop"];

impl SourceAdapter for Zcode {
    fn source_id(&self) -> SourceId {
        ID
    }
    fn settings_path(&self, ctx: &InstallContext) -> PathBuf {
        ctx.root("ZCODE_CONFIG_DIR", ".zcode/cli")
            .join("config.json")
    }
    fn executables(&self) -> &[&str] {
        &["zcode"]
    }
    fn install_hooks(&self, ctx: &InstallContext) -> Result<HookStatus> {
        edit(self, ctx, true)
    }
    fn uninstall_hooks(&self, ctx: &InstallContext) -> Result<HookStatus> {
        edit(self, ctx, false)
    }
    fn hook_status(&self, ctx: &InstallContext) -> Result<HookStatus> {
        let path = self.settings_path(ctx);
        let root = config::read_json(&path)?.unwrap_or(Value::Null);
        let installed = NAMES
            .iter()
            .all(|n| find_in_blocks(&root["hooks"]["events"][*n], |v| owns(v, ctx)));
        let mut status = HookStatus::new(path, installed);
        status.hooks_enabled = Some(root["hooks"]["enabled"] == true);
        Ok(status)
    }
    fn preview_hooks(&self, ctx: &InstallContext) -> Result<String> {
        let handler = handler(ctx)?;
        pretty(json!({"hooks":{"enabled":true,"events":{
            "UserPromptSubmit":[{"hooks":[handler]}],"Stop":[{"hooks":[handler]}]
        }}}))
    }
    fn parse_hook_event(&self, call: HookCall) -> Result<Option<HookEvent>> {
        require_object(&call)?;
        let name = str_at(&call.json, &["hook_event_name"]).to_owned();
        Ok(if NAMES.contains(&name.as_str()) {
            hook_event(ID, call, &name)
        } else {
            None
        })
    }
    fn normalize_event(&self, hook: HookEvent, _ctx: &InstallContext) -> Result<Option<Event>> {
        let ctx = _ctx;
        let call = hook.call;
        let v = &call.json;
        let now = call.now.0;
        let session = optional(str_at(v, &["session_id", "sessionId"]))
            .or_else(|| fallback("ZCODE_SESSION_ID", "CLAUDE_SESSION_ID"));
        let cwd = path_at(v, &["cwd"])
            .or_else(|| fallback("ZCODE_PROJECT_DIR", "CLAUDE_PROJECT_DIR").map(PathBuf::from))
            .unwrap_or(std::env::current_dir()?);
        let hash = session
            .as_ref()
            .map(|session| key(&[&cwd.to_string_lossy(), session]));
        if hook.name == "UserPromptSubmit" {
            if let Some(hash) = &hash {
                modify_timing(ctx, "zcode-timing", hash, |_| {
                    Ok(Some(json!({"startedAt":now})))
                })?;
            }
            let mut event = hook_completion(ID, v, now, String::new());
            event.cwd = Some(cwd);
            event.session_id = session;
            event.kind = EventKind::Started;
            return Ok(Some(event));
        }
        let timing = if let Some(hash) = hash {
            modify_timing(ctx, "zcode-timing", &hash, |old| {
                Ok(old.map(|mut value| {
                    if value["stoppedAt"].as_u64().is_none() {
                        value["stoppedAt"] = json!(now);
                    }
                    value
                }))
            })?
        } else {
            None
        };
        let raw = text(&json!(str_at(
            v,
            &[
                "response",
                "output_content",
                "assistant_message",
                "last_assistant_message"
            ]
        )));
        let project = cwd.file_name().and_then(|p| p.to_str()).unwrap_or("ZCode");
        let blank = raw.is_empty();
        let mut out = hook_completion(ID, v, now, if blank { project.into() } else { raw });
        let scope = session.as_deref().unwrap_or(project);
        let base = format!("zcode-complete:{scope}:{}", out.output);
        out.dedupe_key = Some(
            if let Some(start) = timing.as_ref().and_then(|t| t["startedAt"].as_u64()) {
                format!("{start}:{base}")
            } else {
                base
            },
        );
        out.duration_ms = timing.and_then(|t| {
            t["stoppedAt"]
                .as_u64()?
                .checked_sub(t["startedAt"].as_u64()?)
        });
        out.session_id = session;
        out.cwd = Some(cwd);
        out.skip_summary = blank;
        out.task.get_or_insert_with(|| "ZCode 完成".into());
        Ok(Some(out))
    }
}
fn fallback(a: &str, b: &str) -> Option<String> {
    [a, b]
        .into_iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|value| !value.trim().is_empty())
}
fn handler(ctx: &InstallContext) -> Result<Value> {
    Ok(json!({"type":"process","command":ctx.program()?,"args":ctx.arguments(ID, &[])?}))
}
fn owns(value: &Value, ctx: &InstallContext) -> bool {
    owned_command(value, ID, ctx) || (value["type"] == "process" && owned_process(value, ID, ctx))
}
fn edit(adapter: &Zcode, ctx: &InstallContext, install: bool) -> Result<HookStatus> {
    let path = adapter.settings_path(ctx);
    let desired = install.then(|| handler(ctx)).transpose()?;
    config::edit_json(&path, install, |root| {
        if !install && root["hooks"].get("events").is_none() {
            return Ok(());
        }
        let hooks = config::object_mut(root, "hooks")?;
        if install {
            if let Some(enabled) = hooks.get("enabled") {
                if !enabled.is_boolean() {
                    return Err(crate::Error::Conflict(
                        "hooks.enabled must be a boolean".into(),
                    ));
                }
            }
            hooks.insert("enabled".into(), json!(true));
        }
        let hooks = root.get_mut("hooks").unwrap();
        let events = config::object_mut(hooks, "events")?;
        for name in NAMES {
            apply_event_blocks(events, name, desired.clone(), |v| owns(v, ctx))?;
        }
        Ok(())
    })?;
    adapter.hook_status(ctx)
}
