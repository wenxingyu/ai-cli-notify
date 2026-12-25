use clap::{Args, Parser, Subcommand};
use std::ffi::OsString;
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(
    name = "ai-reminder",
    about = "AI CLI 完成提醒",
    disable_help_subcommand = true,
    args_override_self = true
)]
pub struct Cli {
    #[arg(long, global = true, hide = true)]
    pub data_dir: Option<PathBuf>,
    #[arg(long, global = true, hide = true)]
    pub daemon_endpoint: Option<PathBuf>,
    #[arg(long, global = true, num_args=0..=1, default_missing_value="true")]
    pub json: Option<String>,
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    Start(TaskArgs),
    Stop(NotifyArgs),
    Notify(NotifyArgs),
    Run(RunArgs),
    Watch(WatchArgs),
    Daemon {
        #[command(subcommand)]
        action: DaemonAction,
    },
    Paths,
    EnvStatus {
        #[arg(long, num_args=0..=1, default_missing_value="true")]
        create_example: Option<String>,
    },
    Hooks(HookArgs),
    Config {
        #[arg(long)]
        set: Option<String>,
        #[arg(long, conflicts_with = "set")]
        migrate: bool,
    },
    SummaryTest {
        #[arg(long, alias = "s", default_value = "claude")]
        source: String,
        #[arg(long, num_args=0..=1, default_missing_value="true")]
        notify: Option<String>,
    },
    TelegramCheck,
    OpenFile(OpenArgs),
    OpenWatchLog(OpenArgs),
    Help,
}

#[derive(Subcommand, Debug)]
pub enum DaemonAction {
    Start,
    Stop,
    Restart,
    Status {
        #[arg(long)]
        event_id: Option<String>,
    },
    Health,
    Install,
    Uninstall,
    Autostart {
        #[arg(value_enum, default_value_t = Autostart::Status)]
        mode: Autostart,
    },
    ReloadConfig,
    WatchStatus,
    TestNotification {
        #[arg(long, default_value = "claude")]
        source: String,
        #[arg(long, default_value = "AI CLI daemon test")]
        title: String,
    },
    #[command(hide = true)]
    Serve,
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub enum Autostart {
    Status,
    On,
    Off,
}

#[derive(Args, Debug)]
pub struct TaskArgs {
    #[arg(long, alias = "s", default_value = "claude")]
    pub source: String,
    #[arg(long, aliases=["message","m"])]
    pub task: Option<String>,
}

#[derive(Args, Debug)]
pub struct NotifyArgs {
    #[command(flatten)]
    pub task: TaskArgs,
    #[arg(long, num_args=0..=1, default_missing_value="true")]
    pub force: Option<String>,
    #[arg(long, num_args=0..=1, default_missing_value="true")]
    pub from_hook: Option<String>,
    #[arg(long, num_args=0..=1, default_missing_value="true")]
    pub skip_dedupe: Option<String>,
    #[arg(long, allow_negative_numbers = true)]
    pub duration_minutes: Option<String>,
    #[arg(long, allow_negative_numbers = true)]
    pub duration_ms: Option<String>,
    #[arg(long)]
    pub antigravity_event: Option<String>,
}
impl NotifyArgs {
    pub fn duration(&self) -> Option<u64> {
        fn read(value: Option<&str>) -> Option<f64> {
            let value = value?.trim();
            if value.is_empty() {
                return Some(0.0);
            }
            value
                .parse::<f64>()
                .ok()
                .filter(|number| number.is_finite())
        }
        read(self.duration_minutes.as_deref())
            .map(|minutes| (minutes * 60_000.0) as u64)
            .or_else(|| read(self.duration_ms.as_deref()).map(|ms| ms as u64))
    }
}

#[derive(Args, Debug)]
pub struct RunArgs {
    #[command(flatten)]
    pub task: TaskArgs,
    #[arg(long, num_args=0..=1, default_missing_value="true", require_equals=true)]
    pub force: Option<String>,
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub argv: Vec<OsString>,
}

#[derive(Args, Debug)]
pub struct WatchArgs {
    #[arg(long, aliases=["source","s"], default_value="all")]
    pub sources: String,
    #[arg(long, default_value_t = 1000)]
    pub interval_ms: u64,
    #[arg(long, default_value_t = 3000)]
    pub gemini_quiet_ms: u64,
    #[arg(long)]
    pub claude_quiet_ms: Option<u64>,
    #[arg(long, num_args=0..=1, default_missing_value="true")]
    pub quiet: Option<String>,
}
#[derive(Args, Debug)]
pub struct HookArgs {
    #[arg(long, alias = "t", global = true)]
    pub target: Option<String>,
    #[command(subcommand)]
    pub action: Option<HookAction>,
}
#[derive(Subcommand, Clone, Copy, Debug)]
pub enum HookAction {
    Status,
    Install,
    Uninstall,
    Update,
    Preview,
    Mount,
}

#[derive(Args, Debug)]
pub struct OpenArgs {
    pub positional: Option<PathBuf>,
    #[arg(long, alias = "p")]
    pub path: Option<PathBuf>,
    #[arg(long, num_args=0..=1, default_missing_value="true")]
    pub text: Option<String>,
}
pub fn flag(value: &Option<String>) -> bool {
    value.is_some()
}
