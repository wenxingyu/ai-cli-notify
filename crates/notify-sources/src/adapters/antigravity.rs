use super::{
    hook_completion, jsonl_tail, key, modify_timing, optional, path_at, read_timing, safe_dirs,
    sha, str_at, timestamp,
};
use crate::adapter::{absolute_on, hook_event, owned_argv, pretty, require_object, split_command};
use crate::{
    config, Error, Event, EventKind, HookCall, HookEvent, HookStatus, InstallContext, Result,
    SourceAdapter, SourceId,
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub(crate) struct Antigravity;
const ID: SourceId = SourceId::Antigravity;
const NAME: &str = "ai-cli-complete-notify";

impl SourceAdapter for Antigravity {
    fn source_id(&self) -> SourceId {
        ID
    }
    fn settings_path(&self, ctx: &InstallContext) -> PathBuf {
        ctx.home.join(".gemini/config/hooks.json")
    }
    fn executables(&self) -> &[&str] {
        &["antigravity", "agy"]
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
            let hook = &root[NAME];
            owned(hook, ctx)
                && hook["enabled"] != false
                && hook["Stop"][0]["command"]
                    .as_str()
                    .and_then(split_command)
                    .and_then(|args| args.into_iter().next())
                    .is_some_and(|program| crate::adapter::is_executable(Path::new(&program)))
        });
        Ok(HookStatus::new(path, installed))
    }
    fn preview_hooks(&self, ctx: &InstallContext) -> Result<String> {
        pretty(json!({NAME:desired(ctx)?}))
    }
    fn hook_response(&self, event: Option<&str>) -> Option<&'static str> {
        Some(if event == Some("stop") {
            "{\"decision\":\"allow\"}"
        } else {
            "{}"
        })
    }
    fn parse_hook_event(&self, call: HookCall) -> Result<Option<HookEvent>> {
        require_object(&call)?;
        let name = call.antigravity_event.as_deref().unwrap_or("").to_owned();
        if str_at(&call.json, &["conversationId"]).is_empty()
            || !matches!(name.as_str(), "start" | "stop")
        {
            return Ok(None);
        }
        if name == "stop"
            && (!matches!(
                str_at(&call.json, &["terminationReason"]),
                "model_stop" | "NO_TOOL_CALL"
            ) || call.json["fullyIdle"] != true
                || !call.json["error"].is_null()
                    && call.json["error"] != false
                    && call.json["error"] != "")
        {
            return Ok(None);
        }
        Ok(hook_event(ID, call, &name))
    }
    fn normalize_event(&self, hook: HookEvent, ctx: &InstallContext) -> Result<Option<Event>> {
        let v = &hook.call.json;
        let now = hook.call.now.0;
        let session = str_at(v, &["conversationId"]);
        let session_key = sha(session);
        let prompt_key = sha(v["lastUserInput"].as_str().unwrap_or(""));
        if hook.name == "start" {
            if v["invocationNum"].as_u64().unwrap_or_default() != 0 {
                return Ok(None);
            }
            let random = tempfile::NamedTempFile::new()?;
            let unique = random.path().to_string_lossy();
            let id = key(&[session, &now.to_string(), &unique]);
            let mut raw = json!({"id":id,"startedAt":now,"promptKey":prompt_key});
            if let Some(steps) = v["initialNumSteps"].as_u64().filter(|step| *step != 0) {
                raw["initialNumSteps"] = json!(steps);
            }
            modify_timing(ctx, "antigravity-timing", &session_key, |_| Ok(Some(raw)))?;
            let mut event = hook_completion(ID, v, now, String::new());
            event.kind = EventKind::Started;
            event.session_id = optional(session);
            event.turn_id = optional(&id);
            return Ok(Some(event));
        }
        let Some(timing) = read_timing(ctx, "antigravity-timing", &session_key)? else {
            return Ok(None);
        };
        let Some(started) = timing["startedAt"].as_u64() else {
            return Ok(None);
        };
        let id = str_at(&timing, &["id"]);
        if id.is_empty() || timing["promptKey"] != prompt_key {
            return Ok(None);
        }
        let mut output = str_at(v, &["finalModelOutput"]).replace('\r', "");
        if output.is_empty() {
            output = transcript_reply(v, ctx, &timing, session, started);
        }
        let mut event = hook_completion(ID, v, now, output);
        event.cwd = v["workspacePaths"].as_array().and_then(|paths| {
            paths
                .iter()
                .filter_map(Value::as_str)
                .map(PathBuf::from)
                .find(|p| absolute_on(p, ctx.platform))
        });
        event.session_id = optional(session);
        event.turn_id = optional(id);
        event.duration_ms = Some(now.saturating_sub(started));
        event.dedupe_key = Some(format!("antigravity-complete:{session_key}:{id}"));
        event.task.get_or_insert_with(|| "Antigravity 完成".into());
        Ok(Some(event))
    }
}

fn transcript_reply(
    v: &Value,
    ctx: &InstallContext,
    state: &Value,
    session: &str,
    started: u64,
) -> String {
    if !session
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return String::new();
    }
    let relative = PathBuf::from("brain")
        .join(session)
        .join(".system_generated/logs");
    let path = path_at(v, &["transcriptPath"]).unwrap_or_else(|| {
        ctx.home
            .join(".gemini/antigravity")
            .join(&relative)
            .join("transcript.jsonl")
    });
    if !path.is_absolute()
        || !matches!(
            path.file_name().and_then(|s| s.to_str()),
            Some("transcript.jsonl" | "transcript_full.jsonl")
        )
        || !path.parent().is_some_and(|p| p.ends_with(relative))
    {
        return String::new();
    }
    let Ok(records) = jsonl_tail(&path, 1024 * 1024) else {
        return String::new();
    };
    let mut latest: Option<Value> = None;
    for record in records.into_iter().rev() {
        if record["type"] == "USER_INPUT" && record["source"] == "USER_EXPLICIT" {
            return public_reply(&record, latest.as_ref(), state, started).unwrap_or_default();
        }
        if latest.is_none() && record["type"] == "PLANNER_RESPONSE" && record["source"] == "MODEL" {
            latest = Some(record);
        }
    }
    String::new()
}

fn public_reply(
    user: &Value,
    planner: Option<&Value>,
    state: &Value,
    started: u64,
) -> Option<String> {
    let planner = planner?;
    let user_step = user["step_index"].as_u64()?;
    let planner_step = planner["step_index"].as_u64()?;
    if planner_step <= user_step
        || planner["status"] != "DONE"
        || !(planner["error"].is_null() || planner["error"] == false || planner["error"] == "")
        || planner["tool_calls"]
            .as_array()
            .is_some_and(|calls| !calls.is_empty())
    {
        return None;
    }
    if let Some(boundary) = state["initialNumSteps"].as_u64() {
        if user_step >= boundary || planner_step < boundary {
            return None;
        }
    } else {
        let user_at = timestamp(&user["created_at"])?;
        let planner_at = timestamp(&planner["created_at"])?;
        if started.checked_sub(user_at)? > 10_000 || planner_at < started / 1000 * 1000 {
            return None;
        }
    }
    Some(
        planner["content"]
            .as_str()?
            .replace('\r', "")
            .trim()
            .to_owned(),
    )
}

fn desired(ctx: &InstallContext) -> Result<Value> {
    Ok(json!({
        "PreInvocation":[{"type":"command","command":ctx.command(ID, &["--antigravity-event","start"])?,"timeout":5}],
        "Stop":[{"type":"command","command":ctx.command(ID, &["--antigravity-event","stop"])?,"timeout":60}]
    }))
}

fn owned(hook: &Value, ctx: &InstallContext) -> bool {
    let Some(fields) = hook.as_object() else {
        return false;
    };
    if fields.len() != 2 + usize::from(fields.contains_key("enabled"))
        || fields.get("enabled").is_some_and(|v| !v.is_boolean())
    {
        return false;
    }
    let mut normalized = Vec::new();
    for (event, phase, timeout) in [("PreInvocation", "start", 5), ("Stop", "stop", 60)] {
        let Some(list) = hook[event].as_array().filter(|list| list.len() == 1) else {
            return false;
        };
        let handler = &list[0];
        if handler.as_object().is_none_or(|map| map.len() != 3)
            || handler["timeout"] != timeout
            || handler["type"] != "command"
        {
            return false;
        }
        let Some(mut argv) = handler["command"].as_str().and_then(split_command) else {
            return false;
        };
        if !owned_argv(&argv, ID, ctx) {
            return false;
        }
        let Some(index) = argv.iter().position(|arg| arg == "--antigravity-event") else {
            return false;
        };
        if argv[index + 1] != phase {
            return false;
        }
        argv[index + 1].clear();
        normalized.push(argv);
    }
    normalized[0] == normalized[1]
}

fn edit(adapter: &Antigravity, ctx: &InstallContext, install: bool) -> Result<HookStatus> {
    let path = adapter.settings_path(ctx);
    safe_dirs(&path, 2)?;
    config::edit_json(&path, install, |root| {
        if let Some(hook) = root.get(NAME) {
            if !owned(hook, ctx) {
                return Err(Error::Conflict(
                    "Antigravity hook name contains unmanaged content".into(),
                ));
            }
        }
        if install {
            root[NAME] = desired(ctx)?;
        } else {
            root.as_object_mut().unwrap().remove(NAME);
        }
        Ok(())
    })?;
    adapter.hook_status(ctx)
}
