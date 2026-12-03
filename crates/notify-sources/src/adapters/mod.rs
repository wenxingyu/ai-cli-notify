pub(crate) mod antigravity;
pub(crate) mod claude;
pub(crate) mod codex;
pub(crate) mod deepseek;
pub(crate) mod gemini;
pub(crate) mod grok;
pub(crate) mod herdr;
pub(crate) mod opencode;
pub(crate) mod zcode;

use crate::adapter::{owned_argv, split_command};
use crate::{config, Error, Event, EventKind, InstallContext, Origin, Result, SourceId};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

pub(super) fn sha(bytes: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(bytes.as_ref()))
}

pub(super) fn key(parts: &[&str]) -> String {
    sha(serde_json::to_vec(parts).expect("string arrays serialize"))
}
pub(super) fn str_at<'a>(value: &'a Value, keys: &[&str]) -> &'a str {
    keys.iter()
        .filter_map(|key| value[*key].as_str())
        .map(str::trim)
        .find(|text| !text.is_empty())
        .unwrap_or("")
}
pub(super) fn optional(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_owned())
}
pub(super) fn path_at(value: &Value, keys: &[&str]) -> Option<PathBuf> {
    optional(str_at(value, keys)).map(PathBuf::from)
}

pub(super) fn timestamp(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| {
        let date = chrono::DateTime::parse_from_rfc3339(value.as_str()?).ok()?;
        u64::try_from(date.timestamp_millis()).ok()
    })
}

pub(super) fn text(value: &Value) -> String {
    match value {
        Value::String(s) => s.replace('\r', "").trim().to_owned(),
        Value::Array(list) => list
            .iter()
            .map(text)
            .filter(|txt| !txt.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n"),
        Value::Object(o) => {
            if let Some(
                "tool_use" | "tool_result" | "thinking" | "redacted_thinking" | "reasoning",
            ) = o.get("type").and_then(Value::as_str)
            {
                return String::new();
            }
            ["text", "content", "parts", "message", "value"]
                .iter()
                .filter_map(|key| o.get(*key))
                .map(text)
                .find(|txt| !txt.is_empty())
                .unwrap_or_default()
        }
        _ => String::new(),
    }
}

pub(super) fn hook_completion(source: SourceId, value: &Value, now: u64, output: String) -> Event {
    let mut event = Event::new(source, Origin::Hook, EventKind::Completed, now);
    event.cwd = path_at(value, &["cwd"]);
    event.session_id = optional(str_at(value, &["session_id", "sessionId"]));
    event.task = optional(str_at(value, &["task_info"]));
    event.skip_summary = output.is_empty();
    event.output = output;
    event
}

pub(super) fn jsonl(path: &Path) -> Result<impl Iterator<Item = Value>> {
    let file = BufReader::new(File::open(path)?);
    Ok(file
        .lines()
        .map_while(std::result::Result::ok)
        .filter_map(|line| serde_json::from_str(&line).ok()))
}

pub(super) fn jsonl_tail(path: &Path, limit: u64) -> Result<Vec<Value>> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let start = size.saturating_sub(limit);
    file.seek(SeekFrom::Start(start))?;
    let mut raw = Vec::new();
    file.take(limit).read_to_end(&mut raw)?;
    Ok(raw
        .split(|byte| *byte == b'\n')
        .skip(usize::from(start > 0))
        .filter_map(|line| serde_json::from_slice(line).ok())
        .collect())
}

pub(super) fn jsonl_head(path: &Path, limit: u64) -> Result<Vec<Value>> {
    let mut data = Vec::new();
    File::open(path)?.take(limit).read_to_end(&mut data)?;
    Ok(data
        .split(|b| *b == b'\n')
        .filter_map(|line| serde_json::from_slice(line).ok())
        .collect())
}

pub(super) fn owned_command(value: &Value, source: SourceId, ctx: &InstallContext) -> bool {
    value["command"]
        .as_str()
        .and_then(split_command)
        .is_some_and(|argv| owned_argv(&argv, source, ctx))
}

pub(super) fn owned_process(value: &Value, source: SourceId, ctx: &InstallContext) -> bool {
    let Some(command) = value["command"].as_str() else {
        return false;
    };
    let Some(list) = value["args"].as_array() else {
        return false;
    };
    let mut argv = vec![command.to_owned()];
    for entry in list {
        let Some(arg) = entry.as_str() else {
            return false;
        };
        argv.push(arg.to_owned());
    }
    owned_argv(&argv, source, ctx)
}

pub(super) fn clean_blocks(blocks: &mut Vec<Value>, own: impl Fn(&Value) -> bool) {
    blocks.retain_mut(|block| {
        if let Some(handlers) = block.get_mut("hooks").and_then(Value::as_array_mut) {
            let count = handlers.len();
            handlers.retain(|handler| !own(handler));
            let removed_last_handler = handlers.is_empty() && count != 0;
            return !removed_last_handler
                || block.as_object().is_some_and(|fields| fields.len() > 1);
        }
        !own(block)
    });
}

pub(super) fn find_in_blocks(value: &Value, own: impl Fn(&Value) -> bool) -> bool {
    value.as_array().is_some_and(|blocks| {
        blocks.iter().any(|block| {
            block["hooks"]
                .as_array()
                .is_some_and(|handlers| handlers.iter().any(&own))
        })
    })
}

pub(super) fn migrate_flat(list: &[Value]) -> Result<Value> {
    let mut mapped = Map::new();
    for entry in list {
        let Some(event) = entry["event"].as_str() else {
            return Err(Error::Conflict(
                "legacy hook without an event cannot be migrated safely".into(),
            ));
        };
        let mut handler = entry.clone();
        let members = handler
            .as_object_mut()
            .expect("string event implies object");
        members.remove("event");
        let matcher = members.remove("matcher");
        if !members.contains_key("type") {
            members.insert("type".into(), json!("command"));
        }
        let mut block = json!({"hooks": [handler]});
        if let Some(matcher) = matcher {
            block["matcher"] = matcher;
        }
        mapped
            .entry(event)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .unwrap()
            .push(block);
    }
    Ok(Value::Object(mapped))
}

pub(super) fn apply_event_blocks(
    hooks: &mut Map<String, Value>,
    event: &str,
    desired: Option<Value>,
    own: impl Fn(&Value) -> bool,
) -> Result<()> {
    if let Some(existing) = hooks.get_mut(event) {
        let blocks = existing
            .as_array_mut()
            .ok_or_else(|| Error::Conflict(format!("{event} must contain a hook array")))?;
        let before = blocks.clone();
        clean_blocks(blocks, own);
        if let Some(handler) = desired {
            blocks.push(json!({"hooks": [handler]}));
        }
        if blocks.is_empty() && &before != blocks {
            hooks.remove(event);
        }
    } else if let Some(handler) = desired {
        hooks.insert(event.into(), json!([{"hooks": [handler]}]));
    }
    Ok(())
}

pub(super) fn read_timing(ctx: &InstallContext, folder: &str, id: &str) -> Result<Option<Value>> {
    config::read_json(&ctx.data_dir.join(folder).join(format!("{id}.json")))
}

pub(super) fn write_timing(
    ctx: &InstallContext,
    folder: &str,
    id: &str,
    value: &Value,
) -> Result<()> {
    let dir = ctx.data_dir.join(folder);
    std::fs::create_dir_all(&dir)?;
    config::replace(&dir.join(format!("{id}.json")), &config::encode(value)?)
}

pub(super) fn modify_timing(
    ctx: &InstallContext,
    folder: &str,
    id: &str,
    update: impl FnOnce(Option<Value>) -> Result<Option<Value>>,
) -> Result<Option<Value>> {
    let dir = ctx.data_dir.join(folder);
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{id}.json"));
    let _lock = config::lock(&path.with_extension("lock"))?;
    let old = config::read_json(&path)?;
    let new = update(old.clone())?;
    if old != new {
        if let Some(value) = &new {
            config::replace(&path, &config::encode(value)?)?;
        }
    }
    Ok(new)
}

pub(super) fn safe_dirs(path: &Path, levels: usize) -> Result<()> {
    for directory in path.ancestors().skip(1).take(levels) {
        match std::fs::symlink_metadata(directory) {
            Ok(meta) if !meta.file_type().is_dir() => {
                return Err(Error::Conflict(format!(
                    "unsafe hook directory {}",
                    directory.display()
                )))
            }
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => (),
        }
    }
    Ok(())
}

pub(super) fn task_error(event: &mut Event, source_label: &str) {
    let line = event
        .output
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
        .trim();
    if event.task.is_none() {
        event.task = Some(format!(
            "{source_label} 失败: {}",
            line.chars().take(88).collect::<String>()
        ));
    }
    event.kind = EventKind::Failed;
    event.skip_summary = true;
}
