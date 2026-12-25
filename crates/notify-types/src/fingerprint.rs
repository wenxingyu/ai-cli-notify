use std::path::Path;

/// Canonical deduplication fingerprint shared by channel claims and legacy
/// source ingress.
pub fn fingerprint_key(
    source: &str,
    cwd: Option<&Path>,
    text: &str,
    explicit: Option<&str>,
) -> Option<String> {
    let explicit = explicit.map(str::trim).filter(|key| !key.is_empty());
    if source == "codex" {
        if let Some(key) = explicit.filter(|key| key.starts_with("codex-complete:")) {
            return Some(key.to_owned());
        }
    }
    let normalized = normalize(explicit.unwrap_or(text));
    if normalized.is_empty() {
        return None;
    }
    let normalized =
        String::from_utf16_lossy(&normalized.encode_utf16().take(240).collect::<Vec<_>>());
    let cwd = if explicit.is_some() {
        String::new()
    } else {
        cwd.map(|cwd| normalize(&cwd.to_string_lossy()))
            .unwrap_or_default()
    };
    Some(format!("{}::{cwd}::{normalized}", normalize(source)))
}

fn normalize(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::fingerprint_key;
    use std::path::Path;

    #[test]
    fn normalizes_text_source_and_cwd() {
        assert_eq!(
            fingerprint_key(
                " Claude ",
                Some(Path::new(r"C:\Work  App")),
                "  Fixed\tResult  ",
                None
            )
            .unwrap(),
            fingerprint_key(
                "claude",
                Some(Path::new(r"c:\work app")),
                "fixed result",
                Some("")
            )
            .unwrap()
        );
    }

    #[test]
    fn explicit_keys_drop_cwd_and_keep_codex_structured_keys() {
        let explicit =
            fingerprint_key("claude", Some(Path::new("/a")), "text", Some("  key  ")).unwrap();
        let without_cwd = fingerprint_key("claude", None, "other", Some("key")).unwrap();
        assert_eq!(explicit, without_cwd);
        assert_eq!(
            fingerprint_key(
                "codex",
                Some(Path::new("/a")),
                "text",
                Some("codex-complete:s:t")
            )
            .unwrap(),
            "codex-complete:s:t"
        );
        assert_eq!(
            fingerprint_key("codex", None, "text", Some("  ")).unwrap(),
            "codex::::text"
        );
    }

    #[test]
    fn truncates_to_240_utf16_units_and_rejects_empty_text() {
        let long = "好".repeat(300);
        let key = fingerprint_key("claude", None, &long, None).unwrap();
        let text = key.rsplit("::").next().unwrap();
        assert_eq!(text.encode_utf16().count(), 240);
        assert_eq!(fingerprint_key("claude", None, " \t\n", None), None);
    }
}
