use crate::Profile;
use notify_types::now_ms;
use serde_json::{json, Value};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
};

pub fn event(profile: &Profile, level: &str, event: &str, fields: Value) {
    record(&profile.root(), level, event, fields);
}

fn record(root: &Path, level: &str, event: &str, fields: Value) {
    let mut entry = json!({"ts": now_ms(), "level": level, "event": event});
    if let (Some(entry), Some(fields)) = (entry.as_object_mut(), fields.as_object()) {
        for (key, value) in fields {
            entry.insert(key.clone(), value.clone());
        }
    }
    let Ok(line) = serde_json::to_string(&entry) else {
        return;
    };
    if fs::create_dir_all(root).is_err() {
        return;
    }
    if let Ok(mut file) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(root.join("daemon.log"))
    {
        let _ = writeln!(file, "{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::record;
    use serde_json::{json, Value};

    #[test]
    fn structured_log_appends_json_with_correlation_fields() {
        let root = tempfile::tempdir().unwrap();
        record(
            root.path(),
            "warn",
            "delivery_retry",
            json!({"event_id": "evt-1", "attempts": 2}),
        );
        record(
            root.path(),
            "info",
            "delivery_complete",
            json!({"event_id": "evt-1"}),
        );
        let raw = std::fs::read_to_string(root.path().join("daemon.log")).unwrap();
        let lines: Vec<Value> = raw
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["level"], "warn");
        assert_eq!(lines[0]["event"], "delivery_retry");
        assert_eq!(lines[0]["event_id"], "evt-1");
        assert_eq!(lines[0]["attempts"], 2);
        assert!(lines[0]["ts"].as_u64().is_some());
        assert_eq!(lines[1]["event"], "delivery_complete");
    }
}
