use crate::{Environment, DATA_KEYS, ENV_KEYS};
use chrono::Local;
use serde::Serialize;
use std::{fs, io, path::PathBuf};

#[derive(Clone, Debug)]
pub struct Paths {
    pub cwd: PathBuf,
    pub exe: PathBuf,
    pub home: PathBuf,
    pub data_dir: PathBuf,
    pub legacy_config: PathBuf,
    pub explicit_env: Option<PathBuf>,
    pub candidates: Vec<PathBuf>,
    pub recommended_env: PathBuf,
}
impl Paths {
    pub fn bootstrap() -> io::Result<(Self, Environment)> {
        let start = Environment::from_process();
        let cwd = std::env::current_dir()?;
        let home = if cfg!(windows) {
            start.first(&["USERPROFILE", "HOME"])
        } else {
            start.first(&["HOME", "USERPROFILE"])
        }
        .map(PathBuf::from)
        .unwrap_or_else(|| cwd.clone());
        let exe = std::env::current_exe()?;
        let before = Self::resolve(
            cwd.clone(),
            exe.clone(),
            home.clone(),
            &start,
            cfg!(target_os = "macos"),
        );
        let effective = start.load(&before.candidates, before.explicit_env.as_deref());
        let after = Self::resolve(cwd, exe, home, &effective, cfg!(target_os = "macos"));
        Ok((after, effective))
    }
    pub fn resolve(
        cwd: PathBuf,
        exe: PathBuf,
        home: PathBuf,
        env: &Environment,
        macos: bool,
    ) -> Self {
        let data_dir = env
            .first(&DATA_KEYS)
            .map(|p| cwd.join(p))
            .or_else(|| {
                env.nonempty("APPDATA")
                    .map(|p| cwd.join(p).join("ai-cli-complete-notify"))
            })
            .unwrap_or_else(|| home.join(".ai-cli-complete-notify"));
        let parent = exe.parent().unwrap_or(&cwd);
        let beside = parent.join(".env");
        let here = cwd.join(".env");
        let data = data_dir.join(".env");
        let packaged = env.get("AI_CLI_COMPLETE_NOTIFY_PACKAGED") == Some("1")
            || macos
                && [".app/Contents/Resources/", ".app/Contents/MacOS/"]
                    .into_iter()
                    .any(|segment| exe.to_string_lossy().contains(segment));
        let preferred = if macos && packaged {
            vec![data, here.clone(), beside]
        } else {
            vec![beside, here.clone(), data]
        };
        let explicit_env = env.first(&ENV_KEYS).map(|p| cwd.join(p));
        let recommended_env =
            explicit_env
                .clone()
                .unwrap_or_else(|| if packaged { preferred[0].clone() } else { here });
        let mut candidates = Vec::new();
        for path in explicit_env.iter().cloned().chain(preferred) {
            if !candidates.contains(&path) {
                candidates.push(path);
            }
        }
        let legacy_config = parent.join("config.json");
        Self {
            cwd,
            exe,
            home,
            data_dir,
            legacy_config,
            explicit_env,
            candidates,
            recommended_env,
        }
    }
    pub fn settings(&self) -> PathBuf {
        self.data_dir.join("settings.json")
    }
    pub fn state(&self) -> PathBuf {
        self.data_dir.join("state.json")
    }
    pub fn watch_logs(&self) -> PathBuf {
        self.data_dir.join("watch-logs")
    }
    pub fn active_log(&self) -> PathBuf {
        self.watch_logs()
            .join(format!("watch-{}.log", Local::now().format("%Y-%m-%d")))
    }
    pub fn latest_log(&self) -> Option<PathBuf> {
        fs::read_dir(self.watch_logs())
            .ok()?
            .filter_map(Result::ok)
            .filter(|entry| {
                entry.file_type().is_ok_and(|kind| kind.is_file())
                    && is_watch_log(&entry.file_name().to_string_lossy())
            })
            .max_by_key(|entry| entry.file_name())
            .map(|entry| entry.path())
    }
    pub fn describe(&self) -> serde_json::Value {
        serde_json::json!({
            "dataDir": self.data_dir, "envPath": self.data_dir.join(".env"), "settingsPath": self.settings(),
            "statePath": self.state(), "watchLogsDir": self.watch_logs(), "activeWatchLogPath": self.active_log(),
            "latestWatchLogPath": self.latest_log().unwrap_or_default()
        })
    }
    pub fn env_status(&self, create: bool) -> EnvStatus {
        let loaded = self.candidates.iter().find(|path| path.exists());
        let example = self.recommended_env.with_file_name(".env.example");
        let mut status = EnvStatus {
            ok: true,
            status: if loaded.is_some() {
                "loaded"
            } else {
                "missing"
            },
            data_dir: self.data_dir.clone(),
            env_path: self.recommended_env.clone(),
            loaded_env_path: loaded.cloned().unwrap_or_default(),
            env_exists: loaded.is_some(),
            example_exists: example.exists(),
            example_path: example,
            example_created: false,
            error: String::new(),
        };
        if loaded.is_none() && create && !status.example_exists {
            let text = include_str!("../assets/env.example");
            match notify_storage::create(&status.example_path, text.as_bytes()) {
                Ok(()) => {
                    status.example_created = true;
                    status.example_exists = true;
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    status.example_exists = true
                }
                Err(error) => {
                    status.ok = false;
                    status.error = error.to_string();
                }
            }
        }
        status
    }
}
pub fn is_watch_log(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower
        .strip_prefix("watch-")
        .and_then(|name| name.strip_suffix(".log"))
        .is_some_and(|date| {
            date.len() == 10
                && date.bytes().enumerate().all(|(index, b)| {
                    if matches!(index, 4 | 7) {
                        b == b'-'
                    } else {
                        b.is_ascii_digit()
                    }
                })
        })
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvStatus {
    pub ok: bool,
    pub status: &'static str,
    pub data_dir: PathBuf,
    pub env_path: PathBuf,
    pub loaded_env_path: PathBuf,
    pub env_exists: bool,
    pub example_path: PathBuf,
    pub example_exists: bool,
    pub example_created: bool,
    pub error: String,
}
