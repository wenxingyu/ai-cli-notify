use notify_config::Settings;
use notify_core::format_duration;
use notify_types::{Notification, NotificationKind, Origin};
use regex::{Captures, Regex};
use std::{path::Path, sync::OnceLock};

fn desktop_english(settings: &Settings) -> bool {
    settings.ui().english()
}

fn is_claude_completion(note: &Notification) -> bool {
    note.kind == NotificationKind::Complete
        && note.source == "claude"
        && matches!(note.origin, Origin::Hook | Origin::Watch)
}

pub(crate) fn desktop_titles(settings: &Settings, note: &Notification) -> (String, String) {
    let english = desktop_english(settings);
    match note.kind {
        NotificationKind::Confirm => {
            if english {
                (
                    "Confirmation needed".into(),
                    "Please confirm in the workspace".into(),
                )
            } else {
                ("确认提醒".into(), "请确认任务结果".into())
            }
        }
        NotificationKind::Error => {
            let summary: String = note
                .task
                .output
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .take(4)
                .collect::<Vec<_>>()
                .join("\n")
                .chars()
                .take(280)
                .collect();
            let body = if summary.is_empty() {
                if english {
                    "See the session for details".into()
                } else {
                    "请查看会话输出详情".into()
                }
            } else {
                summary
            };
            (note.task.title.clone(), body)
        }
        NotificationKind::Complete if is_claude_completion(note) => {
            let completion = DesktopCard::new(note, english);
            (completion.title(), completion.body())
        }
        NotificationKind::Complete => {
            let duration = note
                .task
                .duration_ms
                .map(|ms| {
                    format!(
                        "{}{}",
                        if english { "Duration: " } else { "耗时：" },
                        format_duration(ms)
                    )
                })
                .unwrap_or_default();
            (note.task.title.clone(), duration)
        }
    }
}

#[derive(serde::Serialize)]
#[cfg_attr(windows, derive(serde::Deserialize))]
pub(crate) struct DesktopCard {
    pub(crate) heading: String,
    pub(crate) context: String,
    pub(crate) result: String,
    pub(crate) prompt: String,
    pub(crate) duration: String,
    pub(crate) english: bool,
}

impl DesktopCard {
    fn new(note: &Notification, english: bool) -> Self {
        let (heading, project) = if is_claude_completion(note) && note.task.title == "Claude 完成"
        {
            let status = if english {
                "Claude completed"
            } else {
                "Claude 已完成"
            };
            let project = note
                .cwd
                .as_deref()
                .and_then(Path::file_name)
                .map(|name| completion_preview(&name.to_string_lossy(), 40))
                .unwrap_or_default();
            (status.into(), project)
        } else {
            (note.task.title.clone(), String::new())
        };
        Self {
            heading,
            context: project,
            result: completion_preview(&plain_reply(&note.task.output), 120),
            prompt: completion_preview(&note.task.user_text, 65),
            duration: note
                .task
                .duration_ms
                .map(format_duration)
                .unwrap_or_default(),
            english,
        }
    }

    #[cfg(windows)]
    pub(crate) fn for_windows(note: &Notification, settings: &Settings) -> Self {
        let mut card = Self::new(note, desktop_english(settings));
        let source = super::super::source_name(&note.source);
        let project = note
            .cwd
            .as_deref()
            .filter(|_| note.origin != Origin::Cli)
            .and_then(Path::file_name)
            .map(|name| completion_preview(&name.to_string_lossy(), 40));
        card.context = match project {
            Some(project) => format!("{source} · {project}"),
            None => source.into(),
        };
        match note.kind {
            NotificationKind::Confirm => {
                let (title, body) = desktop_titles(settings, note);
                card.heading = title;
                if card.result.is_empty() {
                    card.result = body;
                }
            }
            NotificationKind::Error => {
                if card.result.is_empty() {
                    card.result = desktop_titles(settings, note).1;
                }
                card.heading = if card.english {
                    "Task failed"
                } else {
                    "任务失败"
                }
                .into();
                if card.prompt.is_empty() {
                    card.prompt = completion_preview(&note.task.title, 65);
                }
            }
            NotificationKind::Complete if card.heading.trim().is_empty() => {
                card.heading = if card.english {
                    "Task completed"
                } else {
                    "任务已完成"
                }
                .into();
            }
            NotificationKind::Complete => (),
        }
        card
    }

    pub(crate) fn title(&self) -> String {
        if self.context.is_empty() {
            self.heading.clone()
        } else {
            format!("{} · {}", self.heading, self.context)
        }
    }

    pub(crate) fn body(&self) -> String {
        let (result, task, duration) = if self.english {
            ("Result: ", "Task: ", "Duration: ")
        } else {
            ("结果：", "任务：", "耗时：")
        };
        [
            (result, &self.result),
            (task, &self.prompt),
            (duration, &self.duration),
        ]
        .into_iter()
        .filter(|(_, text)| !text.is_empty())
        .map(|(label, text)| format!("{label}{text}"))
        .collect::<Vec<_>>()
        .join("\n")
    }
}

fn plain_reply(value: &str) -> std::borrow::Cow<'_, str> {
    static MARKUP: OnceLock<Regex> = OnceLock::new();
    MARKUP
        .get_or_init(|| {
            Regex::new(concat!(
                r"(?m)^[ \t]{0,3}(?:#{1,6}[ \t]+|[-*+>][ \t]+|\x60{3,}[^\n]*)",
                r"|\*\*([^*\n]+)\*\*|__([^_\n]+)__|\x60([^\x60\n]+)\x60",
                r"|!?\[([^\]\n]+)\]\([^\)\n]+\)",
            ))
            .expect("static desktop preview pattern")
        })
        .replace_all(value, |capture: &Captures<'_>| {
            capture
                .iter()
                .skip(1)
                .flatten()
                .next()
                .map_or("", |m| m.as_str())
                .to_owned()
        })
}

fn completion_preview(value: &str, limit: usize) -> String {
    let line: String = value
        .split(|ch: char| ch.is_whitespace() || ch.is_control())
        .filter(|word| !word.is_empty())
        .enumerate()
        .flat_map(|(index, word)| (index != 0).then_some(' ').into_iter().chain(word.chars()))
        .take(limit + 1)
        .collect();
    super::super::truncate(&line, limit, "…")
}
