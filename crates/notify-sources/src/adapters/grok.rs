use super::{
    hook_completion, key, optional, read_timing, safe_dirs, sha, str_at, timestamp, write_timing,
};
use crate::adapter::{hook_event, is_executable, pretty, require_object};
use crate::{
    config, Error, Event, EventKind, HookCall, HookEvent, HookStatus, InstallContext, Result,
    SourceAdapter, SourceId,
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub(crate) struct Grok;
const ID: SourceId = SourceId::Grok;
const MARKER: &str = "x-ai-cli-complete-notify";

impl SourceAdapter for Grok {
    fn source_id(&self) -> SourceId {
        ID
    }
    fn settings_path(&self, ctx: &InstallContext) -> PathBuf {
        ctx.root("GROK_HOME", ".grok")
            .join("hooks/ai-cli-complete-notify.json")
    }
    fn executables(&self) -> &[&str] {
        &["grok"]
    }
    fn install_hooks(&self, ctx: &InstallContext) -> Result<HookStatus> {
        edit(self, ctx, true)
    }
    fn uninstall_hooks(&self, ctx: &InstallContext) -> Result<HookStatus> {
        edit(self, ctx, false)
    }
    fn hook_status(&self, ctx: &InstallContext) -> Result<HookStatus> {
        let path = self.settings_path(ctx);
        safe_dirs(&path, 2)?;
        let installed = config::read_json(&path)?.is_some_and(|root| {
            owned(&root, ctx)
                && root["hooks"]["Stop"][0]["hooks"][0]["command"]
                    .as_str()
                    .is_some_and(|path| is_executable(Path::new(path)))
        });
        Ok(HookStatus::new(path, installed))
    }
    fn preview_hooks(&self, ctx: &InstallContext) -> Result<String> {
        pretty(desired(ctx)?)
    }
    fn parse_hook_event(&self, call: HookCall) -> Result<Option<HookEvent>> {
        require_object(&call)?;
        let v = &call.json;
        let name = match str_at(v, &["hookEventName", "hook_event_name"]) {
            "UserPromptSubmit" | "user_prompt_submit" => "UserPromptSubmit",
            "Stop" | "stop" if v["reason"] == "end_turn" => "Stop",
            _ => return Ok(None),
        };
        if !str_at(v, &["subagentType"]).is_empty()
            || str_at(v, &["sessionId", "session_id"]).is_empty()
            || str_at(v, &["promptId"]).is_empty()
            || str_at(v, &["cwd"]).is_empty()
        {
            return Ok(None);
        }
        Ok(hook_event(ID, call, name))
    }
    fn normalize_event(&self, hook: HookEvent, ctx: &InstallContext) -> Result<Option<Event>> {
        let v = &hook.call.json;
        let session = str_at(v, &["sessionId", "session_id"]);
        let prompt = str_at(v, &["promptId"]);
        let session_key = sha(session);
        let turn_key = key(&[session, prompt]);
        let at = timestamp(&v["timestamp"]);
        let now = hook.call.now.0;
        if hook.name == "UserPromptSubmit" {
            if let Some(started) = at {
                write_timing(
                    ctx,
                    "grok-timing",
                    &session_key,
                    &json!({"turnKey":turn_key,"startedAt":started}),
                )?;
            }
            let mut event = hook_completion(ID, v, now, String::new());
            event.kind = EventKind::Started;
            event.turn_id = optional(prompt);
            return Ok(Some(event));
        }
        let timing = read_timing(ctx, "grok-timing", &session_key)?;
        let output =
            str_at(v, &["lastAssistantMessage", "last_assistant_message"]).replace('\r', "");
        let mut event = hook_completion(ID, v, now, output);
        event.turn_id = optional(prompt);
        event.duration_ms = timing
            .filter(|value| value["turnKey"] == turn_key)
            .and_then(|value| at?.checked_sub(value["startedAt"].as_u64()?));
        event.dedupe_key = Some(format!("grok-complete:{turn_key}"));
        event.task.get_or_insert_with(|| "Grok CLI 完成".into());
        Ok(Some(event))
    }
}

fn hooked(command: &str, args: &Value) -> Value {
    json!({
        "UserPromptSubmit":[{"hooks":[{"type":"command","command":command,"args":args,"timeout":5}]}],
        "Stop":[{"hooks":[{"type":"command","command":command,"args":args,"timeout":60}]}]
    })
}
fn digest(hooks: &Value) -> Result<String> {
    Ok(format!("grok-hooks-v1:{}", sha(serde_json::to_vec(hooks)?)))
}
fn desired(ctx: &InstallContext) -> Result<Value> {
    let hooks = hooked(&ctx.program()?, &json!(ctx.arguments(ID, &[])?));
    Ok(json!({MARKER: digest(&hooks)?, "hooks": hooks}))
}
fn owned(root: &Value, ctx: &InstallContext) -> bool {
    let hooks = &root["hooks"];
    let start = &hooks["UserPromptSubmit"][0]["hooks"][0];
    let Some(command) = start["command"].as_str() else {
        return false;
    };
    root.as_object().is_some_and(|map| map.len() == 2)
        && super::owned_process(start, ID, ctx)
        && *hooks == hooked(command, &start["args"])
        && digest(hooks).is_ok_and(|hash| root[MARKER] == hash)
}
fn edit(adapter: &Grok, ctx: &InstallContext, install: bool) -> Result<HookStatus> {
    let path = adapter.settings_path(ctx);
    safe_dirs(&path, 2)?;
    config::edit(&path, install, |before| {
        if let Some(bytes) = before {
            if !owned(&config::decode(bytes)?, ctx) {
                return Err(Error::Conflict(
                    "Grok hook contains unmanaged changes".into(),
                ));
            }
        }
        install.then(|| config::encode(&desired(ctx)?)).transpose()
    })?;
    adapter.hook_status(ctx)
}
