use super::{
    apply_event_blocks, find_in_blocks, hook_completion, jsonl_head, jsonl_tail, key, migrate_flat,
    optional, owned_command, path_at, str_at, task_error, text, timestamp,
};
use crate::adapter::{command_hook, hook_event, pretty, require_object};
use crate::{
    config, Event, EventKind, HookCall, HookEvent, HookStatus, InstallContext, Origin, Result,
    SourceAdapter, SourceId,
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub(crate) struct Claude;
const ID: SourceId = SourceId::Claude;
const EVENTS: [&str; 2] = ["Stop", "Notification"];
const INPUT_NOTIFICATIONS: [&str; 5] = [
    "permission_prompt",
    "worker_permission_prompt",
    "elicitation_dialog",
    "elicitation_url_dialog",
    "agent_needs_input",
];

impl SourceAdapter for Claude {
    fn source_id(&self) -> SourceId {
        ID
    }
    fn settings_path(&self, ctx: &InstallContext) -> PathBuf {
        ctx.home.join(".claude/settings.json")
    }
    fn executables(&self) -> &[&str] {
        &["claude"]
    }
    fn install_hooks(&self, ctx: &InstallContext) -> Result<HookStatus> {
        edit(self, ctx, true)
    }
    fn uninstall_hooks(&self, ctx: &InstallContext) -> Result<HookStatus> {
        edit(self, ctx, false)
    }
    fn hook_status(&self, ctx: &InstallContext) -> Result<HookStatus> {
        let path = self.settings_path(ctx);
        let found = config::read_json(&path)?.is_some_and(|root| {
            let hooks = &root["hooks"];
            EVENTS
                .iter()
                .all(|event| find_in_blocks(&hooks[*event], |entry| owned_command(entry, ID, ctx)))
        });
        Ok(HookStatus::new(path, found))
    }
    fn preview_hooks(&self, ctx: &InstallContext) -> Result<String> {
        let hook = command_hook(ctx.command(ID, &["--force"])?);
        pretty(
            json!({"hooks":{"Stop":[{"hooks":[hook.clone()]}],"Notification":[{"hooks":[hook]}]}}),
        )
    }
    fn parse_hook_event(&self, call: HookCall) -> Result<Option<HookEvent>> {
        require_object(&call)?;
        Ok(match call.json["hook_event_name"].as_str() {
            Some("Stop") => hook_event(ID, call, "Stop"),
            Some("Notification") => hook_event(ID, call, "Notification"),
            _ => None,
        })
    }
    fn normalize_event(&self, hook: HookEvent, ctx: &InstallContext) -> Result<Option<Event>> {
        let notification = hook.name == "Notification";
        let call = hook.call;
        let value = &call.json;
        if value["isSidechain"] == true
            || value["agent_id"].as_str().is_some_and(|id| !id.is_empty())
        {
            return Ok(None);
        }
        let transcript = path_at(value, &["transcript_path"]);
        let head = transcript
            .as_deref()
            .and_then(|p| jsonl_head(p, 64 * 1024).ok())
            .unwrap_or_default();
        let sdk = origin(value).or_else(|| head.iter().find_map(origin)) == Some(true);
        if call.claude_only_interactive && sdk {
            return Ok(None);
        }
        if notification {
            return Ok(input_event(&call, value, transcript.as_deref(), ctx));
        }

        let mut output = text(&value["last_assistant_message"]);
        let mut user = String::new();
        let mut turn = Turn::default();
        if let Some(records) = transcript
            .as_deref()
            .and_then(|p| jsonl_tail(p, 256 * 1024).ok())
        {
            for record in records {
                turn.observe(&record, call.now.0);
            }
            if turn.waiting_on_tool
                || (turn
                    .user_at
                    .is_some_and(|start| turn.assistant_at.is_none_or(|end| start > end))
                    && output.is_empty())
            {
                return Ok(None);
            }
            if output.is_empty() {
                output = turn.assistant.clone();
            }
            user.clone_from(&turn.user);
        }
        if output.is_empty() {
            return Ok(None);
        }
        let mut event = hook_completion(ID, value, call.now.0, output);
        event.user_text = user;
        event.duration_ms = turn.duration();
        let session = event.session_id.clone().unwrap_or_default();
        event.session_title = turn
            .title()
            .or_else(|| registry_title(&ctx.home, &session))
            .map(bounded_title)
            .unwrap_or_default();
        if is_failure(&event.output) {
            task_error(&mut event, "Claude");
        } else {
            event.task.get_or_insert_with(|| "Claude 完成".into());
            event.delay_ms = std::env::var("CLAUDE_HOOK_NOTIFY_DELAY_MS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(1200);
        }
        Ok(Some(event))
    }
}

fn edit(adapter: &Claude, ctx: &InstallContext, install: bool) -> Result<HookStatus> {
    let path = adapter.settings_path(ctx);
    let desired = install
        .then(|| ctx.command(ID, &["--force"]).map(command_hook))
        .transpose()?;
    config::edit_json(&path, install, |root| {
        if let Some(list) = root.get_mut("hooks").and_then(Value::as_array_mut) {
            if install {
                root["hooks"] = migrate_flat(list)?;
            } else {
                list.retain(|v| !owned_command(v, ID, ctx));
                return Ok(());
            }
        }
        if !install && root.get("hooks").is_none() {
            return Ok(());
        }
        let hooks = config::object_mut(root, "hooks")?;
        let names: Vec<_> = hooks.keys().cloned().collect();
        for event in names.into_iter().filter(|e| !EVENTS.contains(&e.as_str())) {
            if hooks[&event].is_array() {
                apply_event_blocks(hooks, &event, None, |v| owned_command(v, ID, ctx))?;
            }
        }
        for event in EVENTS {
            apply_event_blocks(hooks, event, desired.clone(), |v| owned_command(v, ID, ctx))?;
        }
        Ok(())
    })?;
    adapter.hook_status(ctx)
}

fn input_event(
    call: &HookCall,
    value: &Value,
    transcript: Option<&Path>,
    ctx: &InstallContext,
) -> Option<Event> {
    let kind = str_at(value, &["notification_type", "notificationType"]);
    if !INPUT_NOTIFICATIONS.contains(&kind) {
        return None;
    }
    let mut turn = Turn::default();
    if let Some(records) = transcript.and_then(|path| jsonl_tail(path, 256 * 1024).ok()) {
        for record in records {
            turn.observe(&record, call.now.0);
        }
    }
    let session = str_at(value, &["session_id", "sessionId"]).to_owned();
    let message = optional(&text(&value["message"])).or_else(|| optional(&text(&value["title"])));
    let mut event = Event::new(ID, Origin::Hook, EventKind::NeedsInput, call.now.0);
    event.session_id = optional(&session);
    event.cwd = path_at(value, &["cwd"]);
    event.output = message.unwrap_or_default();
    event.user_text = turn.user.clone();
    event.skip_summary = true;
    let turn_token = turn.user_at.map(|at| at.to_string()).unwrap_or_default();
    event.dedupe_key = Some(format!(
        "claude-input:{}",
        key(&[
            session.as_str(),
            kind,
            event.output.as_str(),
            turn_token.as_str()
        ])
    ));
    event.session_title = turn
        .title()
        .or_else(|| registry_title(&ctx.home, &session))
        .map(bounded_title)
        .unwrap_or_default();
    Some(event)
}

fn origin(record: &Value) -> Option<bool> {
    let entry = str_at(record, &["entrypoint"]).to_ascii_lowercase();
    let source = str_at(record, &["promptSource"]).to_ascii_lowercase();
    // The VS Code extension tags interactive user prompts with promptSource "sdk"
    // while keeping entrypoint "claude-vscode"; classify it as interactive.
    if entry == "claude-vscode" {
        Some(false)
    } else if entry == "sdk-cli" || source == "sdk" {
        Some(true)
    } else if entry == "cli" || source == "typed" {
        Some(false)
    } else {
        None
    }
}

fn is_failure(output: &str) -> bool {
    let first = output
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    let first = first
        .trim_start_matches(['⎿', '●', ' ', '✕', '⏺'])
        .to_ascii_lowercase();
    ["api error:", "error:", "error：", "错误:", "错误："]
        .iter()
        .any(|prefix| first.starts_with(prefix))
        || [
            "request failed",
            "request error",
            "authentication failed",
            "authentication error",
            "connection failed",
            "connection error",
            "network error",
            "rate limit",
            "timed out",
            "permission denied",
        ]
        .iter()
        .any(|prefix| {
            first.strip_prefix(prefix).is_some_and(|tail| {
                tail.chars()
                    .next()
                    .is_none_or(|ch| !ch.is_ascii_alphanumeric() && ch != '_')
            })
        })
        || [
            "负载已经达到上限",
            "rate limit",
            "overloaded",
            "over capacity",
            "internal server error",
            "请求超时",
            "timed out",
        ]
        .iter()
        .any(|marker| output.to_lowercase().contains(marker))
}

fn bounded_title(title: String) -> String {
    title.chars().take(120).collect()
}

/// Live sessions publish their display name under `~/.claude/sessions/<pid>.json`.
fn registry_title(home: &Path, session: &str) -> Option<String> {
    if session.is_empty() {
        return None;
    }
    let mut derived = None;
    for entry in std::fs::read_dir(home.join(".claude").join("sessions"))
        .ok()?
        .flatten()
    {
        if entry.path().extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let Ok(bytes) = std::fs::read(entry.path()) else {
            continue;
        };
        let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
            continue;
        };
        if value["sessionId"].as_str() != Some(session) {
            continue;
        }
        let name = text(&value["name"]);
        if name.is_empty() {
            continue;
        }
        if value["nameSource"].as_str() == Some("derived") {
            derived.get_or_insert(name);
        } else {
            return Some(name);
        }
    }
    derived
}

#[derive(Default)]
pub(crate) struct Turn {
    sdk: bool,
    user_at: Option<u64>,
    assistant_at: Option<u64>,
    due: Option<u64>,
    waiting_on_tool: bool,
    notified: bool,
    cwd: Option<PathBuf>,
    custom_title: Option<String>,
    ai_title: Option<String>,
    user: String,
    assistant: String,
}

fn has_block(record: &Value, kind: &str) -> bool {
    record["message"]["content"]
        .as_array()
        .is_some_and(|blocks| blocks.iter().any(|b| b["type"] == kind))
}

impl Turn {
    fn duration(&self) -> Option<u64> {
        self.assistant_at?.checked_sub(self.user_at?)
    }

    fn title(&self) -> Option<String> {
        self.custom_title
            .as_deref()
            .or(self.ai_title.as_deref())
            .map(str::to_owned)
    }

    pub(crate) fn deadline(&self, interactive_only: bool) -> Option<u64> {
        self.due
            .filter(|_| !self.notified && !self.waiting_on_tool && !(self.sdk && interactive_only))
    }

    pub(crate) fn note_origin(&mut self, record: &Value) {
        if record["isSidechain"] != true
            && record["agent_id"].as_str().is_none()
            && origin(record) == Some(true)
        {
            self.sdk = true;
        }
    }

    fn observe(&mut self, record: &Value, now: u64) {
        if record["isSidechain"] == true || record["agent_id"].as_str().is_some() {
            return;
        }
        self.note_origin(record);
        if let Some(path) = path_at(record, &["cwd"]) {
            self.cwd = Some(path);
        }
        let time = timestamp(&record["timestamp"]).unwrap_or(now);
        match record["type"].as_str() {
            Some("custom-title") => self.custom_title = optional(&text(&record["customTitle"])),
            Some("ai-title") => self.ai_title = optional(&text(&record["aiTitle"])),
            Some("user") if has_block(record, "tool_result") => {
                self.waiting_on_tool = true;
                self.due = None;
            }
            Some("user") => {
                self.user_at = Some(time);
                self.assistant_at = None;
                self.user = text(&record["message"]);
                self.assistant.clear();
                self.waiting_on_tool = false;
                self.notified = false;
                self.due = None;
            }
            Some("assistant") if has_block(record, "tool_use") => {
                self.waiting_on_tool = true;
                self.due = None;
            }
            Some("assistant") => {
                let output = text(&record["message"]);
                if !output.is_empty() {
                    self.assistant_at = Some(time);
                    self.assistant = output;
                    self.waiting_on_tool = false;
                }
            }
            _ => (),
        }
    }

    pub(crate) fn ingest(&mut self, record: &Value, now: u64, quiet_ms: u64, seed: bool) {
        if record["isSidechain"] == true || record["agent_id"].as_str().is_some() {
            return;
        }
        let assistant = record["type"] == "assistant"
            && !has_block(record, "tool_use")
            && !text(&record["message"]).is_empty();
        self.observe(record, now);
        if assistant && !seed {
            self.due = Some(now.saturating_add(quiet_ms.max(500)));
        }
    }

    pub(crate) fn flush(
        &mut self,
        session: &str,
        now: u64,
        interactive_only: bool,
    ) -> Option<Event> {
        if (self.sdk && interactive_only)
            || self.notified
            || self.waiting_on_tool
            || self.due.is_none_or(|due| due > now)
        {
            return None;
        }
        self.due = None;
        let mut event = Event::new(ID, Origin::Watch, EventKind::Completed, now);
        event.session_id = optional(session);
        event.session_title = self.title().map(bounded_title).unwrap_or_default();
        event.cwd = self.cwd.clone();
        event.user_text = self.user.clone();
        event.output = self.assistant.clone();
        event.duration_ms = self
            .assistant_at?
            .checked_sub(self.user_at.unwrap_or(self.assistant_at?));
        self.notified = true;
        if is_failure(&event.output) {
            task_error(&mut event, "Claude");
        } else {
            event.task = Some("Claude 完成".into());
        }
        Some(event)
    }
}
