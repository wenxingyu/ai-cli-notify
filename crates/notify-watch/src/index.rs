use crate::{backend::overlaps, Changes};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, Metadata},
    path::{Path, PathBuf},
    time::SystemTime,
};

const MAX_INDEX: usize = 32_768;
const ACTIVE_MS: u64 = 30_000;

#[derive(Clone, Copy)]
struct Entry {
    size: u64,
    modified: SystemTime,
    active_until: u64,
    seed_end: u64,
}

pub(crate) struct Index {
    pub root: PathBuf,
    accepts: fn(&Path) -> bool,
    pub recursive: bool,
    entries: HashMap<PathBuf, Entry>,
    pub dirty: HashSet<PathBuf>,
}

impl Index {
    pub fn new(root: PathBuf, accepts: fn(&Path) -> bool, recursive: bool) -> Self {
        Self {
            root,
            accepts,
            recursive,
            entries: HashMap::new(),
            dirty: HashSet::new(),
        }
    }

    pub fn changed(&mut self, changes: &Changes, now: u64, starting: bool) -> bool {
        let accepts = self.accepts;
        let relevant: Vec<_> = changes
            .paths
            .iter()
            .filter(|p| overlaps(p, &self.root))
            .collect();
        let refresh = !relevant.is_empty() || changes.reconcile;
        let structural = relevant.iter().any(|path| {
            self.root.starts_with(path)
                || (changes.structural
                    && !accepts(path)
                    && (path.is_dir() || self.entries.keys().any(|entry| entry.starts_with(path))))
        });
        if changes.reconcile || structural {
            self.scan(now, starting, changes.reconcile);
        } else {
            for path in relevant.into_iter().filter(|p| accepts(p)) {
                match path.symlink_metadata() {
                    Ok(meta) if meta.is_file() => self.upsert(path, &meta, now, true, false),
                    Ok(_) => self.remove(path),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => self.remove(path),
                    Err(_) => (),
                }
            }
        }
        refresh
    }

    fn scan(&mut self, now: u64, starting: bool, reconcile: bool) {
        let mut dirs = vec![self.root.clone()];
        let mut seen = HashSet::new();
        let mut complete = true;
        let mut examined = 0;
        while let Some(dir) = dirs.pop() {
            if !dir.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
                continue;
            }
            let Ok(files) = fs::read_dir(&dir) else {
                complete = false;
                continue;
            };
            for result in files {
                examined += 1;
                if examined > MAX_INDEX {
                    complete = false;
                    dirs.clear();
                    break;
                }
                let Ok(entry) = result else {
                    complete = false;
                    continue;
                };
                let path = entry.path();
                match entry.file_type() {
                    Ok(kind) if kind.is_dir() && self.recursive => dirs.push(path),
                    Ok(kind) if kind.is_file() && (self.accepts)(&path) => {
                        if let Ok(meta) = entry.metadata() {
                            self.upsert(&path, &meta, now, reconcile, starting);
                            seen.insert(path);
                        } else {
                            complete = false;
                        }
                    }
                    _ => (),
                }
            }
        }
        if complete {
            self.entries.retain(|path, _| seen.contains(path));
        }
        self.dirty.retain(|path| self.entries.contains_key(path));
    }

    fn upsert(&mut self, path: &Path, meta: &Metadata, now: u64, hinted: bool, starting: bool) {
        let size = meta.len();
        let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let old = self.entries.get(path).copied();
        if old.is_none() && self.entries.len() == MAX_INDEX {
            return;
        }
        let new_activity = !starting && old.is_none_or(|entry| size != entry.size);
        let active_until = if new_activity {
            now.saturating_add(ACTIVE_MS)
        } else {
            old.map_or(0, |entry| entry.active_until)
        };
        if hinted || old.is_none_or(|entry| entry.size != size || entry.modified != modified) {
            self.dirty.insert(path.to_owned());
        }
        let seed_end = old.map_or(if starting { size } else { 0 }, |entry| entry.seed_end);
        self.entries.insert(
            path.to_owned(),
            Entry {
                size,
                modified,
                active_until,
                seed_end,
            },
        );
    }

    fn remove(&mut self, path: &Path) {
        self.entries.remove(path);
        self.dirty.remove(path);
    }

    pub fn candidates(&self, top_n: usize, now: u64, limit: usize) -> Vec<PathBuf> {
        let mut entries: Vec<_> = self.entries.iter().collect();
        entries.sort_unstable_by_key(|(path, entry)| (std::cmp::Reverse(entry.modified), *path));
        entries
            .into_iter()
            .enumerate()
            .filter_map(|(index, (path, entry))| {
                (index < top_n || entry.active_until > now).then_some(path)
            })
            .take(limit)
            .cloned()
            .collect()
    }

    pub fn latest(&self) -> Option<&Path> {
        self.latest_where(|_| true)
    }

    pub fn latest_where(&self, predicate: impl Fn(&Path) -> bool) -> Option<&Path> {
        self.entries
            .iter()
            .filter(|(path, _)| predicate(path))
            .max_by_key(|(path, entry)| (entry.modified, *path))
            .map(|(path, _)| path.as_path())
    }

    pub fn contains(&self, path: &Path) -> bool {
        self.entries.contains_key(path)
    }

    pub fn seed_end(&self, path: &Path) -> u64 {
        self.entries.get(path).map_or(0, |entry| entry.seed_end)
    }

    pub fn paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.entries.keys()
    }
}
