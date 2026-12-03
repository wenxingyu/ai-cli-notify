mod args;
mod delivery;
mod runtime;
mod watch;

fn main() -> std::process::ExitCode {
    std::process::ExitCode::from(runtime::entry())
}
