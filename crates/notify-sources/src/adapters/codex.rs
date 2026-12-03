use super::{
    apply_event_blocks, find_in_blocks, hook_completion, jsonl, key, modify_timing, optional,
    owned_command, path_at, str_at, text, timestamp,
};
use crate::adapter::{command_hook, hook_event, pretty, require_object};
use crate::{
    config, Event, EventKind, HookCall, HookEvent, HookStatus, InstallContext, Origin, Result,
    SourceAdapter, SourceId,
};
use serde_json::{json, Value};
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;

pub(crate) struct Codex;
const ID: SourceId = SourceId::Codex;
const NAMES: [&str; 2] = ["UserPromptSubmit", "Stop"];

impl SourceAdapter for Codex {
    fn source_id(&self) -> SourceId {
        ID
    }
    fn settings_path(&self, ctx: &InstallContext) -> PathBuf {
        ctx.root("CODEX_HOME", ".codex").join("hooks.json")
    }
    fn executables(&self) -> &[&str] {
        &["codex"]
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
            NAMES
                .iter()
                .all(|name| find_in_blocks(&root["hooks"][*name], |v| owned_command(v, ID, ctx)))
        });
        Ok(HookStatus::new(path, installed))
    }
    fn preview_hooks(&self, ctx: &InstallContext) -> Result<String> {
        let (start, stop) = handlers(ctx)?;
        pretty(json!({"hooks":{"UserPromptSubmit":[{"hooks":[start]}],"Stop":[{"hooks":[stop]}]}}))
    }
    fn parse_hook_event(&self, call: HookCall) -> Result<Option<HookEvent>> {
        require_object(&call)?;
        let name = str_at(&call.json, &["hook_event_name"]);
        if !NAMES.contains(&name)
            || str_at(&call.json, &["session_id"]).is_empty()
            || str_at(&call.json, &["turn_id"]).is_empty()
        {
            return Ok(None);
        }
        let name = name.to_owned();
        Ok(hook_event(ID, call, &name))
    }
    fn normalize_event(&self, hook: HookEvent, ctx: &InstallContext) -> Result<Option<Event>> {
        let call = hook.call;
        let value = &call.json;
        let session = str_at(value, &["session_id"]);
        let turn = str_at(value, &["turn_id"]);
        let hash = key(&[session, turn]);
        let now = call.now.0;
        if hook.name == "UserPromptSubmit" {
            modify_timing(ctx, "codex-timing", &hash, |current| {
                Ok(current.or_else(|| Some(json!({"startedAt":now}))))
            })?;
            let mut event = hook_completion(ID, value, now, String::new());
            event.kind = EventKind::Started;
            event.turn_id = optional(turn);
            return Ok(Some(event));
        }
        let mut info = Transcript::default();
        if let Some(path) = path_at(value, &["transcript_path"]) {
            if let Ok(records) = jsonl(&path) {
                for record in records {
                    info.observe(&record, turn);
                }
            }
        }
        if info.child || subagent(value) || is_goal_active(&info.goal) {
            return Ok(None);
        }
        let mut output = text(&value["last_assistant_message"]);
        if output.is_empty() {
            output = info.output;
        }
        let timing = modify_timing(ctx, "codex-timing", &hash, |current| {
            let start = current
                .as_ref()
                .and_then(|v| v["startedAt"].as_u64())
                .or(info.started);
            let end = current.as_ref().and_then(|v| v["stoppedAt"].as_u64());
            Ok(start.map(|start| {
                json!({"startedAt":start, "stoppedAt":end.unwrap_or_else(|| {
                    info.completed.filter(|ts| *ts >= start).unwrap_or(now)
                })})
            }))
        })?;
        let mut event = hook_completion(ID, value, now, output);
        event.turn_id = optional(turn);
        event.duration_ms = timing.as_ref().and_then(|v| {
            v["stoppedAt"]
                .as_u64()?
                .checked_sub(v["startedAt"].as_u64()?)
        });
        if event.cwd.is_none() {
            event.cwd = info.cwd;
        }
        event.dedupe_key = Some(completion_key(session, turn));
        event.task.get_or_insert_with(|| "Codex 完成".into());
        Ok(Some(event))
    }
}

fn handlers(ctx: &InstallContext) -> Result<(Value, Value)> {
    let start = command_hook(ctx.command(ID, &[])?);
    let mut stop = start.clone();
    stop["async"] = json!(true);
    stop["timeout"] = json!(120);
    Ok((start, stop))
}

fn edit(adapter: &Codex, ctx: &InstallContext, install: bool) -> Result<HookStatus> {
    let path = adapter.settings_path(ctx);
    let (start, stop) = if install {
        let (a, b) = handlers(ctx)?;
        (Some(a), Some(b))
    } else {
        (None, None)
    };
    config::edit_json(&path, install, |root| {
        if !install && root.get("hooks").is_none() {
            return Ok(());
        }
        let hooks = config::object_mut(root, "hooks")?;
        for (name, handler) in NAMES.into_iter().zip([start, stop]) {
            apply_event_blocks(hooks, name, handler, |v| owned_command(v, ID, ctx))?;
        }
        Ok(())
    })?;
    adapter.hook_status(ctx)
}

pub(crate) fn completion_key(session: &str, turn: &str) -> String {
    format!("codex-complete:{}", key(&[session, turn]))
}

fn subagent(value: &Value) -> bool {
    str_at(value, &["thread_source"]).eq_ignore_ascii_case("subagent")
        || value["source"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case("subagent"))
        || !value["source"]["subagent"].is_null()
        || value["agent_role"]
            .as_str()
            .is_some_and(|role| role.eq_ignore_ascii_case("guardian"))
}

fn is_goal_active(status: &str) -> bool {
    matches!(status.to_ascii_lowercase().as_str(), "active" | "paused")
}

fn goal_status(value: &Value) -> &str {
    let wrapped = str_at(&value["goal"], &["status"]);
    if wrapped.is_empty() {
        str_at(value, &["status"])
    } else {
        wrapped
    }
}

fn turn_id(value: &Value) -> &str {
    let id = str_at(value, &["turn_id", "turnId"]);
    if id.is_empty() {
        str_at(&value["goal"], &["turn_id", "turnId"])
    } else {
        id
    }
}

fn completion_text(value: &Value) -> String {
    [
        "last_agent_message",
        "last_assistant_message",
        "assistant_message",
        "message",
        "content",
        "text",
    ]
    .iter()
    .map(|key| text(&value[*key]))
    .find(|s| !s.is_empty())
    .unwrap_or_default()
}

#[derive(Default)]
struct Transcript {
    meta_seen: bool,
    child: bool,
    goal: String,
    started: Option<u64>,
    completed: Option<u64>,
    cwd: Option<PathBuf>,
    output: String,
}

impl Transcript {
    fn observe(&mut self, record: &Value, active_turn: &str) {
        let payload = &record["payload"];
        if record["type"] == "session_meta" && !self.meta_seen {
            self.meta_seen = true;
            self.child = subagent(payload);
            self.cwd = path_at(payload, &["cwd"]);
        }
        if record["type"] != "event_msg" {
            return;
        }
        let id = turn_id(payload);
        match payload["type"].as_str() {
            Some("thread_goal_updated") if id.is_empty() || id == active_turn => {
                self.goal = goal_status(payload).to_owned()
            }
            Some("task_started") if id == active_turn => {
                self.started = timestamp(&record["timestamp"])
            }
            Some("task_complete") if id == active_turn => {
                self.completed = timestamp(&record["timestamp"]);
                self.output = completion_text(payload);
            }
            _ => (),
        }
    }
}

#[derive(Default, PartialEq)]
enum Fork {
    #[default]
    Normal,
    Copying,
    WaitingForUser,
    Live,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WatchOptions {
    pub token_grace_ms: u64,
    pub final_answer_quiet_ms: u64,
    pub empty_phase_quiet_ms: u64,
    pub strict_final_answer: bool,
}

impl Default for WatchOptions {
    fn default() -> Self {
        Self {
            token_grace_ms: 1500,
            final_answer_quiet_ms: 800,
            empty_phase_quiet_ms: 15_000,
            strict_final_answer: true,
        }
    }
}

struct Pending {
    due: u64,
    waits_for_token: bool,
    event: Event,
}

#[derive(Default)]
pub(crate) struct Session {
    first_meta: bool,
    child: bool,
    fork: Fork,
    fork_parent: Option<String>,
    parent_agent: Option<String>,
    cwd: Option<PathBuf>,
    turn: String,
    turns: HashSet<String>,
    turn_order: VecDeque<String>,
    emitted: HashSet<String>,
    emitted_order: VecDeque<String>,
    goal: String,
    goal_turn: String,
    user: String,
    output: String,
    started: Option<u64>,
    pending_input: HashSet<String>,
    anonymous: usize,
    async_pending: bool,
    pending_completion: Option<Pending>,
}

impl Session {
    pub(crate) fn deadline(&self) -> Option<u64> {
        self.pending_completion.as_ref().map(|pending| pending.due)
    }

    pub(crate) fn parent(&self) -> Option<&str> {
        self.fork_parent.as_deref()
    }
    pub(crate) fn turns(&self) -> &HashSet<String> {
        &self.turns
    }

    pub(crate) fn flush(&mut self, now: u64) -> Option<Event> {
        if self
            .pending_completion
            .as_ref()
            .is_none_or(|pending| pending.due > now)
        {
            return None;
        }
        self.take_completion()
    }

    fn take_completion(&mut self) -> Option<Event> {
        let event = self.pending_completion.take()?.event;
        if self.input_pending() || self.blocked() {
            return None;
        }
        if event
            .turn_id
            .as_ref()
            .is_some_and(|turn| self.emitted.contains(turn))
        {
            return None;
        }
        Some(event)
    }

    fn begin(&mut self, id: &str, now: u64) {
        self.turn = id.to_owned();
        if !id.is_empty() {
            remember(&mut self.turns, &mut self.turn_order, id);
        }
        self.started = Some(now);
        self.user.clear();
        self.output.clear();
        self.pending_input.clear();
        self.anonymous = 0;
        self.async_pending = false;
    }

    fn input_pending(&self) -> bool {
        !self.pending_input.is_empty() || self.anonymous != 0 || self.async_pending
    }
    fn blocked(&self) -> bool {
        self.child
            || (is_goal_active(&self.goal)
                && (self.goal_turn.is_empty() || self.goal_turn == self.turn))
    }
    fn build(&self, session: &str, kind: EventKind, now: u64) -> Event {
        let mut event = Event::new(ID, Origin::Watch, kind, now);
        event.session_id = optional(session);
        event.parent_session_id = self
            .parent_agent
            .clone()
            .or_else(|| self.fork_parent.clone());
        event.turn_id = optional(&self.turn);
        event.cwd = self.cwd.clone();
        event.user_text = self.user.clone();
        event.output = self.output.clone();
        event.duration_ms = self.started.and_then(|start| now.checked_sub(start));
        event
    }

    fn completion(&self, session: &str, at: u64) -> Event {
        let mut event = self.build(session, EventKind::Completed, at);
        event.dedupe_key = (!self.turn.is_empty()).then(|| completion_key(session, &self.turn));
        event.task = Some("Codex 完成".into());
        event.skip_summary = event.output.is_empty();
        event
    }

    pub(crate) fn ingest(
        &mut self,
        session: &str,
        record: &Value,
        parent_turns: Option<&HashSet<String>>,
        now: u64,
        seed: bool,
        options: WatchOptions,
    ) -> Vec<Event> {
        let payload = &record["payload"];
        let kind = str_at(payload, &["type"]);
        let record_type = str_at(record, &["type"]);
        let record_at = timestamp(&record["timestamp"]).unwrap_or(now);
        let id = turn_id(payload);
        if record_type == "session_meta" {
            if !self.first_meta {
                self.first_meta = true;
                self.child = subagent(payload);
                self.fork_parent = optional(str_at(payload, &["forked_from_id", "forkedFromId"]));
                self.parent_agent = optional(str_at(
                    &payload["source"]["subagent"]["thread_spawn"],
                    &["parent_thread_id"],
                ));
                self.cwd = path_at(payload, &["cwd"]);
                if self.fork_parent.is_some() {
                    self.fork = Fork::Copying;
                }
            }
            return Vec::new();
        }
        let user = kind == "user_message" || (kind == "message" && payload["role"] == "user");
        let begins = (record_type == "turn_context" || kind == "task_started") && !id.is_empty();
        match self.fork {
            Fork::Copying
                if kind == "thread_settings_applied"
                    && str_at(payload, &["thread_id", "threadId"]) == session =>
            {
                self.fork = Fork::WaitingForUser;
                return Vec::new();
            }
            Fork::Copying
                if !seed
                    && begins
                    && parent_turns
                        .is_some_and(|turns| !turns.is_empty() && !turns.contains(id)) =>
            {
                self.fork = Fork::Live
            }
            Fork::WaitingForUser if user && !seed => self.fork = Fork::Live,
            Fork::Copying | Fork::WaitingForUser => return Vec::new(),
            _ => (),
        }
        let mut output = Vec::new();
        if self.child {
            return output;
        }
        if begins || user {
            if let Some(event) = self.take_completion() {
                output.push(event);
            }
            if let Some(path) = path_at(payload, &["cwd"]) {
                self.cwd = Some(path);
            }
            if begins && (self.turn != id || kind == "task_started") {
                self.begin(id, record_at);
                if !seed && kind == "task_started" {
                    output.push(self.build(session, EventKind::Started, record_at));
                }
            }
            if user {
                // A response to an asynchronous input can resume without a turn ID.
                // The following explicit completion supplies the ID in that case.
                if self.async_pending && id.is_empty() {
                    self.turn.clear();
                }
                self.pending_input.clear();
                self.anonymous = 0;
                self.async_pending = false;
                self.user = completion_text(payload);
                self.started = Some(record_at);
                self.output.clear();
            }
            return output;
        }
        if kind == "thread_goal_updated" {
            self.goal = goal_status(payload).to_owned();
            self.goal_turn = if id.is_empty() {
                self.turn.clone()
            } else {
                id.to_owned()
            };
            if self.blocked() {
                self.pending_completion = None;
            }
        } else if kind == "task_complete" && !seed && !self.blocked() && !self.input_pending() {
            if !id.is_empty() && id != self.turn && !self.turn.is_empty() {
                return output;
            }
            if !id.is_empty() {
                self.turn = id.to_owned();
                remember(&mut self.turns, &mut self.turn_order, id);
            }
            self.pending_completion = None;
            if !self.turn.is_empty()
                && !remember(&mut self.emitted, &mut self.emitted_order, &self.turn)
            {
                return output;
            }
            let completion = completion_text(payload);
            if !completion.is_empty() {
                self.output = completion;
            }
            output.push(self.completion(session, record_at));
        } else if kind == "token_count" && !seed {
            if let Some(pending) = self
                .pending_completion
                .as_mut()
                .filter(|p| p.waits_for_token)
            {
                pending.due = now.saturating_add(options.token_grace_ms.max(200));
            }
        } else if !seed
            && (kind == "agent_message" || kind == "message" && payload["role"] == "assistant")
        {
            self.pending_completion = None;
            let reply = completion_text(payload);
            if !reply.is_empty() {
                self.output = reply;
            }
            if !self.blocked() && !self.input_pending() && !self.emitted.contains(&self.turn) {
                let phase = str_at(payload, &["phase"]);
                let timing = if phase.eq_ignore_ascii_case("final_answer") {
                    Some((options.final_answer_quiet_ms.max(300), false))
                } else if phase.is_empty() && !options.strict_final_answer {
                    Some((options.empty_phase_quiet_ms.max(3000), true))
                } else {
                    None
                };
                self.pending_completion = timing.map(|(quiet, waits_for_token)| Pending {
                    due: now.saturating_add(quiet),
                    waits_for_token,
                    event: self.completion(session, record_at),
                });
            }
        } else if record_type == "response_item" {
            self.observe_item(session, kind, payload, record_at, seed, &mut output);
        } else if matches!(kind, "turn_aborted" | "task_failed" | "agent_reasoning") {
            self.pending_completion = None;
        }
        output
    }

    fn observe_item(
        &mut self,
        session: &str,
        kind: &str,
        payload: &Value,
        at: u64,
        seed: bool,
        output: &mut Vec<Event>,
    ) {
        if matches!(
            kind,
            "reasoning"
                | "function_call"
                | "function_call_output"
                | "custom_tool_call"
                | "custom_tool_call_output"
                | "web_search_call"
                | "tool_use"
        ) {
            self.pending_completion = None;
        }
        let tool = str_at(payload, &["name", "function_name"]);
        let tool = if tool.is_empty() {
            str_at(&payload["function"], &["name"])
        } else {
            tool
        };
        let call_id = str_at(
            payload,
            &["call_id", "id", "tool_call_id", "function_call_id"],
        );
        match kind {
            "function_call" | "custom_tool_call" | "tool_use"
                if matches!(tool, "request_user_input" | "request_user_input_async") =>
            {
                self.pending_completion = None;
                if self.pending_input.len().saturating_add(self.anonymous) >= 1024 {
                    self.async_pending = true;
                    return;
                }
                if call_id.is_empty() {
                    self.anonymous += 1;
                } else {
                    self.pending_input.insert(call_id.into());
                }
                self.async_pending |= tool == "request_user_input_async";
                if !seed {
                    let mut event = self.build(session, EventKind::NeedsInput, at);
                    let raw = payload
                        .get("arguments")
                        .or_else(|| payload["function"].get("arguments"))
                        .unwrap_or(&Value::Null);
                    let arguments = raw
                        .as_str()
                        .and_then(|raw| serde_json::from_str(raw).ok())
                        .unwrap_or_else(|| raw.clone());
                    event.output = request_text(&arguments);
                    event.skip_summary = true;
                    event.dedupe_key = Some(format!(
                        "codex-input:{}",
                        key(&[session, &self.turn, call_id, &event.output])
                    ));
                    output.push(event);
                }
            }
            "function_call_output" | "custom_tool_call_output" if self.input_pending() => {
                let matched = if call_id.is_empty() && self.anonymous > 0 {
                    self.anonymous -= 1;
                    true
                } else {
                    self.pending_input.remove(call_id)
                };
                if matched && !seed {
                    let kind = if self.input_pending() {
                        EventKind::InputAcknowledged
                    } else {
                        EventKind::InputResolved
                    };
                    output.push(self.build(session, kind, at));
                }
            }
            _ => (),
        }
    }
}

fn remember(set: &mut HashSet<String>, order: &mut VecDeque<String>, id: &str) -> bool {
    if !set.insert(id.to_owned()) {
        return false;
    }
    order.push_back(id.to_owned());
    if order.len() > 8192 {
        if let Some(oldest) = order.pop_front() {
            set.remove(&oldest);
        }
    }
    true
}

fn request_text(data: &Value) -> String {
    let mut lines = Vec::new();
    if let Some(questions) = data["questions"].as_array() {
        for question in questions {
            let header = str_at(question, &["header"]);
            if !header.is_empty() {
                lines.push(header.to_owned());
            }
            push_question(&mut lines, question);
        }
    } else {
        push_question(&mut lines, data);
    }
    if lines.is_empty() {
        "需要你确认下一步？".into()
    } else {
        lines.join("\n")
    }
}

fn push_question(lines: &mut Vec<String>, question: &Value) {
    let prompt = str_at(question, &["question", "title"]);
    if !prompt.is_empty() {
        lines.push(if prompt.ends_with(['?', '？']) {
            prompt.into()
        } else {
            format!("{prompt}？")
        });
    }
    if let Some(options) = question["options"].as_array() {
        let labels: Vec<_> = options
            .iter()
            .map(|value| value.as_str().unwrap_or_else(|| str_at(value, &["label"])))
            .filter(|label| !label.is_empty())
            .collect();
        if !labels.is_empty() {
            lines.push(format!("选项: {}", labels.join(" / ")));
        }
    }
}
