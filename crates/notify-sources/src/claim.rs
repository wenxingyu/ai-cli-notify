use crate::{config, Result};
use serde_json::json;
use std::fs::{self, File};
use std::path::{Path, PathBuf};

pub struct ClaimStore {
    root: PathBuf,
    window_ms: u64,
}
pub enum ClaimOutcome {
    Duplicate,
    Acquired(Claim),
}

/// The file descriptor owns an OS lock. Process death releases it, including on Windows.
pub struct Claim {
    _owner: File,
    accepted_at: PathBuf,
}

impl ClaimStore {
    pub fn new(root: impl AsRef<Path>, window_ms: u64) -> Self {
        Self {
            root: root.as_ref().to_owned(),
            window_ms,
        }
    }

    pub fn acquire(&self, key: &str, now: u64) -> Result<ClaimOutcome> {
        fs::create_dir_all(&self.root)?;
        let hash = crate::adapters::sha(key);
        let accepted_at = self.root.join(format!("{hash}.json"));
        let lock = config::lock(&self.root.join(format!("{hash}.lock")))?;
        let claim = Claim {
            _owner: lock,
            accepted_at,
        };
        if let Some(state) = config::read_json(&claim.accepted_at)? {
            if let Some(at) = state["acceptedAt"]
                .as_u64()
                .filter(|at| now.saturating_sub(*at) < self.window_ms)
            {
                if let Some(queue_path) = state["publishing"].as_str() {
                    // The previous process may have died after the inbox rename.
                    if Path::new(queue_path).try_exists()? {
                        claim.commit(at)?;
                        return Ok(ClaimOutcome::Duplicate);
                    }
                } else {
                    return Ok(ClaimOutcome::Duplicate);
                }
            }
        }
        Ok(ClaimOutcome::Acquired(claim))
    }
}

impl Claim {
    pub(crate) fn prepare_publish(&self, path: &Path, accepted_at: u64) -> Result<()> {
        config::replace(
            &self.accepted_at,
            &config::encode(&json!({"acceptedAt":accepted_at,"publishing":path}))?,
        )
    }

    pub fn commit(self, accepted_at: u64) -> Result<()> {
        config::replace(
            &self.accepted_at,
            &config::encode(&json!({"acceptedAt":accepted_at}))?,
        )
    }
    pub fn release(self) {
        drop(self);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovers_interruption_on_either_side_of_the_inbox_rename() {
        let root = tempfile::tempdir().unwrap();
        let store = ClaimStore::new(root.path().join("claims"), 1000);
        let inbox = root.path().join("inbox.json");
        let ClaimOutcome::Acquired(claim) = store.acquire("turn", 100).unwrap() else {
            panic!("first claim");
        };
        claim.prepare_publish(&inbox, 100).unwrap();
        drop(claim);
        let ClaimOutcome::Acquired(claim) = store.acquire("turn", 101).unwrap() else {
            panic!("missing inbox can retry");
        };
        claim.prepare_publish(&inbox, 101).unwrap();
        fs::write(&inbox, b"{}\n").unwrap();
        drop(claim);
        assert!(matches!(
            store.acquire("turn", 102).unwrap(),
            ClaimOutcome::Duplicate
        ));
        fs::remove_file(inbox).unwrap();
        assert!(matches!(
            store.acquire("turn", 103).unwrap(),
            ClaimOutcome::Duplicate
        ));
    }
}
