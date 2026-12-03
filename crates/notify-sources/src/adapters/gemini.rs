use super::{
    apply_event_blocks, clean_blocks, find_in_blocks, hook_completion, migrate_flat, optional,
    owned_command, str_at, text, timestamp,
};
use crate::adapter::{command_hook, hook_event, pretty, require_object};
use crate::{
    config, Event, EventKind, HookCall, HookEvent, HookStatus, InstallContext, Origin, Result,
    SourceAdapter, SourceId,
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub(crate) struct Gemini;
const ID: SourceId = SourceId::Gemini;

impl SourceAdapter for Gemini {
    fn source_id(&self) -> SourceId {
        ID
    }
    fn settings_path(&self, ctx: &InstallContext) -> PathBuf {
        ctx.home.join(".gemini/settings.json")
    }
    fn executables(&self) -> &[&str] {
        &["gemini"]
    }
    fn install_hooks(&self, ctx: &InstallContext) -> Result<HookStatus> {
        edit(self, ctx, true)
    }
    fn uninstall_hooks(&self, ctx: &InstallContext) -> Result<HookStatus> {
        edit(self, ctx, false)
    }
    fn hook_status(&self, ctx: &InstallContext) -> Result<HookStatus> {
        let path = self.settings_path(ctx);
        let installed = config::read_json(&path)?.is_some_and(|root| {
            let hooks = &root["hooks"];
            if let Some(legacy) = hooks.as_array() {
                return legacy.iter().any(|handler| {
                    handler["event"] == "AfterAgent" && owned_command(handler, ID, ctx)
                });
            }
            let after_agent = &hooks["AfterAgent"];
            find_in_blocks(after_agent, |handler| owned_command(handler, ID, ctx))
                || after_agent.as_array().is_some_and(|entries| {
                    entries.iter().any(|handler| {
                        handler.get("hooks").is_none() && owned_command(handler, ID, ctx)
                    })
                })
        });
        Ok(HookStatus::new(path, installed))
    }
    fn preview_hooks(&self, ctx: &InstallContext) -> Result<String> {
        pretty(
            json!({"hooks":{"AfterAgent":[{"hooks":[command_hook(ctx.command(ID, &["--force"])?)]}]}}),
        )
    }
    fn parse_hook_event(&self, call: HookCall) -> Result<Option<HookEvent>> {
        require_object(&call)?;
        let name = str_at(&call.json, &["hook_event_name"]);
        let legacy = name.is_empty()
            && (call.json.get("prompt_response").is_some()
                || call.json.get("output_content").is_some());
        Ok(if name == "AfterAgent" || legacy {
            hook_event(ID, call, "AfterAgent")
        } else {
            None
        })
    }
    fn normalize_event(&self, hook: HookEvent, _ctx: &InstallContext) -> Result<Option<Event>> {
        let call = hook.call;
        let value = &call.json;
        let output = str_at(
            value,
            &[
                "prompt_response",
                "output_content",
                "response",
                "assistant_message",
            ],
        )
        .replace('\r', "");
        let mut event = hook_completion(ID, value, call.now.0, output);
        event.user_text = text(&json!(str_at(value, &["prompt", "user_message"])));
        event.task.get_or_insert_with(|| "Gemini 完成".into());
        let file = str_at(value, &["transcript_path"]);
        let scope = if file.is_empty() {
            str_at(value, &["session_id", "sessionId"])
        } else {
            file
        };
        event.dedupe_key = completion_key(scope, &event.output);
        Ok(Some(event))
    }
}
pub(crate) fn completion_key(scope: &str, output: &str) -> Option<String> {
    if output.trim().is_empty() {
        return None;
    }
    let scope = scope
        .rsplit(['/', '\\'])
        .find(|component| !component.is_empty())
        .unwrap_or("unknown")
        .to_lowercase();
    Some(format!(
        "gemini-complete:{scope}:{}",
        output.replace('\r', "").trim()
    ))
}

fn edit(adapter: &Gemini, ctx: &InstallContext, install: bool) -> Result<HookStatus> {
    let path = adapter.settings_path(ctx);
    let desired = install
        .then(|| ctx.command(ID, &["--force"]).map(command_hook))
        .transpose()?;
    config::edit_json(&path, install, |root| {
        if let Some(list) = root.get_mut("hooks").and_then(Value::as_array_mut) {
            if install {
                root["hooks"] = migrate_flat(list)?;
            } else {
                clean_blocks(list, |v| owned_command(v, ID, ctx));
                return Ok(());
            }
        }
        if !install && root.get("hooks").is_none() {
            return Ok(());
        }
        let hooks = config::object_mut(root, "hooks")?;
        if let Some(blocks) = hooks
            .get_mut("AfterAgent")
            .and_then(Value::as_array_mut)
            .filter(|_| install)
        {
            // Convert legacy flat third-party handlers without changing matcher or options.
            for block in blocks.iter_mut().filter(|v| {
                v["command"].is_string() && v.get("hooks").is_none() && !owned_command(v, ID, ctx)
            }) {
                let mut handler = block.clone();
                let matcher = handler.as_object_mut().and_then(|m| m.remove("matcher"));
                *block = json!({"hooks":[handler]});
                if let Some(matcher) = matcher {
                    block["matcher"] = matcher;
                }
            }
        }
        apply_event_blocks(hooks, "AfterAgent", desired, |v| owned_command(v, ID, ctx))
    })?;
    adapter.hook_status(ctx)
}

#[derive(Default)]
pub(crate) struct GeminiSnapshot {
    count: usize,
    user: String,
    output: String,
    began: Option<u64>,
    ended: Option<u64>,
    due: Option<u64>,
}

impl GeminiSnapshot {
    pub(crate) fn deadline(&self) -> Option<u64> {
        self.due
    }

    pub(crate) fn ingest(&mut self, snapshot: &Value, now: u64, quiet_ms: u64, seed: bool) {
        let Some(messages) = snapshot["messages"].as_array() else {
            return;
        };
        if messages.len() < self.count {
            *self = Self::default();
            for message in messages {
                self.observe(message);
            }
        } else {
            for message in &messages[self.count..] {
                self.observe(message);
                if !seed && message["type"] == "gemini" && !self.output.is_empty() {
                    self.due = Some(now.saturating_add(quiet_ms.max(500)));
                }
            }
        }
        self.count = messages.len();
    }

    fn observe(&mut self, message: &Value) {
        match message["type"].as_str() {
            Some("user") => {
                self.began = timestamp(&message["timestamp"]);
                self.user = text(message);
                self.ended = None;
                self.output.clear();
                self.due = None;
            }
            Some("gemini") => {
                self.ended = timestamp(&message["timestamp"]);
                let output = text(message);
                if !output.is_empty() {
                    self.output = output;
                }
            }
            _ => (),
        }
    }
    pub(crate) fn flush(&mut self, path: &Path, now: u64) -> Option<Event> {
        if self.due.is_none_or(|deadline| deadline > now) {
            return None;
        }
        self.due = None;
        let mut event = Event::new(SourceId::Gemini, Origin::Watch, EventKind::Completed, now);
        let scope = path.to_str()?;
        event.session_id = path.file_name().and_then(|name| optional(name.to_str()?));
        event.output = self.output.clone();
        event.user_text = self.user.clone();
        event.duration_ms = self.ended?.checked_sub(self.began?);
        event.dedupe_key = completion_key(scope, &event.output);
        event.task = Some("Gemini 完成".into());
        Some(event)
    }
}
