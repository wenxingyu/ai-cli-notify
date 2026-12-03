mod adapter;
mod adapters;
mod claim;
mod config;
mod ingress;
mod session;
mod wire;

pub use adapter::{
    adapter, adapters, Configuration, HookStatus, InstallContext, Installation, Platform,
    SourceAdapter, Transport,
};
pub use adapters::codex::WatchOptions as CodexWatchOptions;
pub use adapters::deepseek::mount as mount_deepseek_desktop;
pub use claim::{Claim, ClaimOutcome, ClaimStore};
pub use config::{Error, Result};
pub use ingress::{accept, CompletionPolicy, Receipt};
pub use session::WatchSessions;
pub use wire::{Clock, Event, EventKind, HookCall, HookEvent, Origin, SourceId};
