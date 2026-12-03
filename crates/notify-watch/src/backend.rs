use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
        Arc,
    },
    time::{Duration, Instant},
};

const CAPACITY: usize = 1024;

enum Signal {
    Event(notify::Event, Instant),
    Lost,
    Wake,
}

#[derive(Default)]
pub struct Changes {
    pub paths: Vec<PathBuf>,
    pub structural: bool,
    pub reconcile: bool,
    pub first_received: Option<Instant>,
}

#[derive(Clone, Debug)]
pub struct Root {
    pub path: PathBuf,
    pub recursive: bool,
}

pub struct Backend {
    watcher: Option<RecommendedWatcher>,
    subscriptions: BTreeMap<PathBuf, RecursiveMode>,
    send: SyncSender<Signal>,
    receive: Receiver<Signal>,
    overflow: Arc<AtomicBool>,
}

impl Default for Backend {
    fn default() -> Self {
        let (send, receive) = mpsc::sync_channel(CAPACITY);
        Self {
            watcher: None,
            subscriptions: BTreeMap::new(),
            send,
            receive,
            overflow: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl Backend {
    pub fn waker(&self) -> impl Fn() + Send + Sync + 'static {
        let send = self.send.clone();
        move || {
            let _ = send.try_send(Signal::Wake);
        }
    }

    /// Re-register when roots appear, disappear, or the backend reports lost events.
    pub fn sync(&mut self, roots: &[Root], rebuild: bool) -> notify::Result<()> {
        let mut wanted = BTreeMap::new();
        for root in roots {
            if root.path.is_dir() {
                let mode = if root.recursive {
                    RecursiveMode::Recursive
                } else {
                    RecursiveMode::NonRecursive
                };
                wanted
                    .entry(root.path.clone())
                    .and_modify(|old| {
                        if root.recursive {
                            *old = mode;
                        }
                    })
                    .or_insert(mode);
            }
            if let Some(parent) = root.path.ancestors().skip(1).find(|p| p.is_dir()) {
                wanted
                    .entry(parent.to_owned())
                    .or_insert(RecursiveMode::NonRecursive);
            }
        }
        if self.watcher.is_some() && !rebuild && self.subscriptions == wanted {
            return Ok(());
        }
        let send = self.send.clone();
        let overflow = Arc::clone(&self.overflow);
        #[cfg(target_os = "macos")]
        let aliases = {
            // FSEvents reports paths under the canonical watch root, for example /private/var.
            let mut aliases: Vec<_> = wanted
                .keys()
                .filter_map(|path| {
                    let resolved = path.canonicalize().ok()?;
                    (resolved != *path).then(|| (resolved, path.clone()))
                })
                .collect();
            aliases.sort_by_key(|(path, _)| std::cmp::Reverse(path.components().count()));
            aliases
        };
        // Close old handles before registering. Callers reconcile after changing coverage.
        self.watcher = None;
        self.subscriptions.clear();
        let mut watcher =
            notify::recommended_watcher(move |message: notify::Result<notify::Event>| {
                let signal = match message {
                    Ok(event) if matches!(event.kind, EventKind::Access(_)) => return,
                    Ok(event) => {
                        #[cfg(target_os = "macos")]
                        let event = restore_aliases(event, &aliases);
                        Signal::Event(event, Instant::now())
                    }
                    Err(_) => Signal::Lost,
                };
                if let Err(TrySendError::Full(_)) = send.try_send(signal) {
                    overflow.store(true, Ordering::Release);
                }
            })?;
        for (dir, mode) in &wanted {
            watcher.watch(dir, *mode)?;
        }
        self.watcher = Some(watcher);
        self.subscriptions = wanted;
        Ok(())
    }

    pub fn online(&self) -> bool {
        self.watcher.is_some()
    }

    pub fn wait(&self, timeout: Duration) -> Changes {
        let mut changes = Changes::default();
        let mut process = |signal| match signal {
            Signal::Wake => (),
            Signal::Lost => changes.reconcile = true,
            Signal::Event(event, received) => {
                changes.first_received.get_or_insert(received);
                changes.reconcile |= event.need_rescan() || event.paths.is_empty();
                changes.structural |= matches!(
                    event.kind,
                    EventKind::Create(_)
                        | EventKind::Remove(_)
                        | EventKind::Modify(notify::event::ModifyKind::Name(_))
                        | EventKind::Any
                );
                changes.paths.extend(event.paths);
            }
        };
        if let Ok(signal) = self.receive.recv_timeout(timeout) {
            process(signal);
            for signal in self.receive.try_iter().take(CAPACITY) {
                process(signal);
            }
        }
        changes.reconcile |= self.overflow.swap(false, Ordering::AcqRel);
        changes.paths.sort_unstable();
        changes.paths.dedup();
        changes
    }
}

#[cfg(target_os = "macos")]
fn restore_aliases(mut event: notify::Event, aliases: &[(PathBuf, PathBuf)]) -> notify::Event {
    for path in &mut event.paths {
        if let Some(alias) = aliases.iter().find_map(|(canonical, root)| {
            path.strip_prefix(canonical)
                .ok()
                .map(|suffix| root.join(suffix))
        }) {
            *path = alias;
        }
    }
    event
}

pub(crate) fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}
