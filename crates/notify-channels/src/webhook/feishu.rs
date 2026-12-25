use super::{limited, Options, MARKER};
use crate::{platform, Rendered};
use notify_config::{Environment, Settings};
use regex::{Captures, Regex};
use serde_json::{json, Value};
use std::sync::OnceLock;

pub(super) fn feishu_card(
    opts: &Options,
    cfg: &Settings,
    env: &Environment,
    text: &Rendered,
    output: &str,
) -> Value {
    static CARD: OnceLock<Value> = OnceLock::new();
    static LOGOS: OnceLock<Value> = OnceLock::new();
    static IMAGES: OnceLock<Regex> = OnceLock::new();
    static KEY: OnceLock<Regex> = OnceLock::new();
    static MARKER_PREFIX: OnceLock<Regex> = OnceLock::new();
    let card = CARD.get_or_init(|| {
        serde_json::from_str(include_str!("../../assets/feishu-card.json"))
            .expect("built-in Feishu card")
    });
    let logos = LOGOS.get_or_init(|| {
        serde_json::from_str(include_str!("../../assets/feishu-logos.json"))
            .expect("built-in Feishu logos")
    });
    let key = KEY.get_or_init(|| Regex::new(r"^img_[A-Za-z0-9_-]+$").unwrap());
    let output = IMAGES
        .get_or_init(|| Regex::new(r"!\[([^\]]*)\]\(([^)]+)\)").unwrap())
        .replace_all(output, |matched: &Captures<'_>| {
            if key.is_match(&matched[2]) {
                return matched[0].to_owned();
            }
            let label = if matched[1].is_empty() {
                "请在原会话查看"
            } else {
                &matched[1]
            };
            format!("[图片：{label}]")
        });
    let source = text.source.to_ascii_lowercase();
    let custom_logo = match source.as_str() {
        "antigravity" => "FEISHU_ANTIGRAVITY_LOGO_KEY",
        "grok cli" => "FEISHU_GROK_LOGO_KEY",
        _ => "",
    };
    let theme = platform::card_theme(cfg, env);
    let logo = env
        .nonempty(custom_logo)
        .filter(|logo| key.is_match(logo))
        .or_else(|| logos[&source][theme].as_str())
        .or_else(|| logos[&source]["light"].as_str())
        .or_else(|| logos["claude"]["light"].as_str())
        .unwrap_or("");
    let mut card = opts.template.clone().unwrap_or_else(|| card.clone());
    let task = MARKER_PREFIX
        .get_or_init(|| Regex::new(r"^AI提醒(?:\s+|$)").unwrap())
        .replace(text.task.trim(), "");
    let completion_label =
        !custom_logo.is_empty() && !text.has_summary && task == format!("{} 完成", text.source);
    let template_task = card.to_string().contains("{TASK_INFO}");
    let inject_task = !task.is_empty() && !template_task && !completion_label;
    let output = escape_angles(&limited(&output, 3000));
    let vars = [
        (
            "FOLDER_NAME",
            if text.project.is_empty() {
                "未知项目"
            } else {
                &text.project
            },
        ),
        ("COMPLETE_TIME", &text.timestamp),
        ("SPENT_TIME", text.duration.as_deref().unwrap_or("未知")),
        ("CLI_NAME", &text.source),
        ("logo", logo),
        ("TASK_INFO", &task),
        ("OUTPUT_CONTENT", &output),
    ];
    substitute(&mut card, &vars);
    let marker_present = card.to_string().contains(MARKER);
    let elements = if card["body"]["elements"].is_array() {
        card["body"]["elements"].as_array_mut()
    } else {
        card["elements"].as_array_mut()
    };
    if let Some(elements) = elements {
        if inject_task && (output.is_empty() || text.has_summary) {
            let label = if text.has_summary {
                "AI提醒 AI摘要"
            } else if custom_logo.is_empty() {
                "AI提醒 原文"
            } else {
                "AI提醒"
            };
            elements.push(markdown(format!("**{label}**\n\n{}", escape_angles(&task))));
        }
        if let Some(failure) = &text.summary_failure {
            elements.push(markdown(format!(
                "**AI提醒 AI摘要**：{}",
                escape_angles(failure)
            )));
        }
        if !output.is_empty() {
            elements.push(json!({"tag":"hr","margin":"12px 0 12px 0"}));
            let label = if text.has_summary || text.summary_failure.is_some() {
                "原文"
            } else {
                "AI提醒 原文"
            };
            elements.push(markdown(format!("**{label}**\n\n{output}")));
        }
        if !marker_present
            && !elements.iter().any(|el| {
                el["content"]
                    .as_str()
                    .is_some_and(|text| text.contains(MARKER))
            })
        {
            let hint = if source == "antigravity" && completion_label && output.is_empty() {
                "\n\n未能读取本轮回复正文，请在 Antigravity 中查看。"
            } else {
                ""
            };
            elements.push(markdown(format!("**{MARKER}**{hint}")));
        }
    }
    card
}

fn markdown(content: String) -> Value {
    json!({"tag":"markdown","content":content,"text_align":"left","text_size":"normal_v2","margin":"8px 0 0 0"})
}

fn escape_angles(text: &str) -> String {
    text.replace('<', "&lt;").replace('>', "&gt;")
}

fn substitute(value: &mut Value, vars: &[(&str, &str)]) {
    static PLACEHOLDERS: OnceLock<Regex> = OnceLock::new();
    match value {
        Value::String(text) => {
            let pattern = PLACEHOLDERS.get_or_init(|| Regex::new(r"\$?\{(FOLDER_NAME|COMPLETE_TIME|SPENT_TIME|CLI_NAME|logo|TASK_INFO|OUTPUT_CONTENT)\}").unwrap());
            *text = pattern
                .replace_all(text, |capture: &Captures<'_>| {
                    vars.iter()
                        .find(|(key, _)| *key == &capture[1])
                        .map_or("", |(_, val)| *val)
                        .to_owned()
                })
                .into_owned();
        }
        Value::Array(list) => list.iter_mut().for_each(|value| substitute(value, vars)),
        Value::Object(map) => map.values_mut().for_each(|value| substitute(value, vars)),
        _ => (),
    }
}
