use std::{env, fs, path::PathBuf};

fn main() {
    let exe = env::current_exe().expect("exe path");
    let root: PathBuf = exe.parent().expect("exe directory").to_owned();
    let state = root.join("plugin.state");
    let args: Vec<_> = env::args().skip(1).collect();
    if args.first().map(String::as_str) != Some("plugin") {
        std::process::exit(1);
    }
    match args.get(1).map(String::as_str) {
        Some("list") => {
            let entry = fs::read_to_string(&state)
                .ok()
                .map(|enabled| {
                    format!("{{\"plugin_id\":\"8liang.herdr-ai-notify\",\"enabled\":{enabled}}}")
                })
                .unwrap_or_default();
            println!("{{\"result\":{{\"plugins\":[{entry}]}}}}");
        }
        Some("install") => fs::write(&state, "false").expect("record install"),
        Some("enable") => fs::write(&state, "true").expect("record enable"),
        Some("uninstall") => fs::remove_file(&state).expect("record uninstall"),
        Some("config-dir") => println!("{}", root.join("配置 Herdr").display()),
        _ => std::process::exit(1),
    }
}
