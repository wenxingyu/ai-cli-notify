// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> std::process::ExitCode {
    #[cfg(windows)]
    if let Some(status) = notify_channels::run_windows_popup() {
        return status;
    }
    ai_cli_notify_lib::run();
    std::process::ExitCode::SUCCESS
}
