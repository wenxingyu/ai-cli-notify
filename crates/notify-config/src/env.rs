use regex::Regex;
use serde::Serialize;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::LazyLock,
};

pub const DATA_KEYS: [&str; 4] = [
    "AI_CLI_COMPLETE_NOTIFY_DATA_DIR",
    "AICLI_COMPLETE_NOTIFY_DATA_DIR",
    "TASKPULSE_DATA_DIR",
    "AI_REMINDER_DATA_DIR",
];
pub const ENV_KEYS: [&str; 4] = [
    "AI_CLI_COMPLETE_NOTIFY_ENV_PATH",
    "AICLI_COMPLETE_NOTIFY_ENV_PATH",
    "TASKPULSE_ENV_PATH",
    "AI_REMINDER_ENV_PATH",
];

static LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?m)^[\t ]*(?:export[\t ]+)?([\w.-]+)(?:[\t ]*=[\t ]*|:[\t ]+)(('(\\'|[^'])*'|"(\\"|[^"])*"|`(\\`|[^`])*`|[^#\r\n]+)?)[\t ]*(?:#.*)?$"#).expect("dotenv grammar")
});

fn parse(content: &str) -> BTreeMap<String, String> {
    let content = content
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    LINE.captures_iter(&content)
        .map(|parts| {
            let raw = parts[2].trim();
            let value = if raw.len() >= 2 && raw.starts_with('"') && raw.ends_with('"') {
                raw[1..raw.len() - 1]
                    .replace("\\n", "\n")
                    .replace("\\r", "\r")
            } else if raw.len() >= 2
                && ((raw.starts_with('\'') && raw.ends_with('\''))
                    || (raw.starts_with('`') && raw.ends_with('`')))
            {
                raw[1..raw.len() - 1].to_owned()
            } else {
                raw.to_owned()
            };
            (parts[1].into(), value)
        })
        .collect()
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialSource {
    pub source: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub env_file: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shadows_env_file: Option<bool>,
}

#[derive(Clone, Default)]
pub struct Environment {
    inherited: BTreeMap<String, String>,
    values: BTreeMap<String, String>,
    file: BTreeMap<String, String>,
    pub loaded_path: Option<PathBuf>,
    explicit: bool,
}
impl Environment {
    pub fn from_process() -> Self {
        Self::new(
            std::env::vars_os()
                .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?))),
        )
    }
    pub fn new(pairs: impl IntoIterator<Item = (String, String)>) -> Self {
        let inherited: BTreeMap<_, _> = pairs
            .into_iter()
            .map(|(key, value)| (env_key(&key), value))
            .collect();
        Self {
            values: inherited.clone(),
            inherited,
            ..Self::default()
        }
    }
    pub fn get(&self, key: &str) -> Option<&str> {
        self.values.get(&env_key(key)).map(String::as_str)
    }
    pub fn nonempty(&self, key: &str) -> Option<&str> {
        self.get(key)
            .map(str::trim)
            .filter(|value| !value.is_empty())
    }
    pub fn first(&self, keys: &[&str]) -> Option<&str> {
        keys.iter().find_map(|key| self.nonempty(key))
    }
    pub fn iter(&self) -> impl Iterator<Item = (&String, &String)> {
        self.values.iter()
    }
    pub fn load(mut self, candidates: &[PathBuf], explicit: Option<&Path>) -> Self {
        if let Some(path) = candidates.iter().find(|path| path.exists()) {
            if let Ok(Some(bytes)) = notify_storage::read(path, 2 * 1024 * 1024) {
                self.file = parse(&String::from_utf8_lossy(&bytes))
                    .into_iter()
                    .map(|(key, value)| (env_key(&key), value))
                    .collect();
                self.explicit = explicit == Some(path);
                for (key, value) in &self.file {
                    if self.explicit || !self.inherited.contains_key(key) {
                        self.values.insert(key.clone(), value.clone());
                    }
                }
                self.loaded_path = Some(path.clone());
            }
        }
        self
    }

    pub fn describe(&self, key: &str, settings_present: bool) -> CredentialSource {
        if self.nonempty(key).is_none() {
            return CredentialSource {
                source: if settings_present {
                    "settings"
                } else {
                    "missing"
                },
                env_file: None,
                shadows_env_file: None,
            };
        }
        let key = env_key(key);
        let in_file = self.file.get(&key);
        let inherited = self.inherited.get(&key);
        let from_file = in_file.is_some() && (self.explicit || inherited.is_none());
        CredentialSource {
            source: if from_file {
                "env-file"
            } else {
                "process-environment"
            },
            env_file: Some(self.loaded_path.clone().unwrap_or_default()),
            shadows_env_file: Some(
                !self.explicit
                    && in_file
                        .zip(inherited)
                        .is_some_and(|(file, env)| file.trim() != env.trim()),
            ),
        }
    }
}

fn env_key(name: &str) -> String {
    if cfg!(windows) {
        name.to_ascii_uppercase()
    } else {
        name.into()
    }
}
