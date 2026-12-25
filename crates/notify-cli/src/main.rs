mod args;
mod delivery;
mod runtime;
mod watch;

fn main() -> std::process::ExitCode {
    #[cfg(windows)]
    if let Some(status) = notify_channels::run_windows_popup() {
        return status;
    }
    std::process::ExitCode::from(runtime::entry())
}
