use minicode_kernel::js_trim;
use minicode_protocol::HarnessId;

pub const NEW_SESSION_TITLE: &str = "New session";

pub fn format_session_title(harness: HarnessId, title: &str) -> String {
    let title = js_trim(title);
    if title.is_empty() {
        return harness.as_str().to_owned();
    }
    format!("{} · {title}", harness.as_str())
}

pub fn session_display_title<'t>(title: &'t str, harness: HarnessId, product: &str) -> &'t str {
    let label = harness.as_str();
    if let Some(rest) = title
        .strip_prefix(label)
        .and_then(|rest| rest.strip_prefix(" · "))
    {
        return rest;
    }
    if title == label || title == product {
        return NEW_SESSION_TITLE;
    }
    title
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLAUDE: HarnessId = HarnessId::new("claude");
    const PI: HarnessId = HarnessId::new("pi");

    #[test]
    fn a_title_is_prefixed_with_its_harness_label() {
        assert_eq!(
            format_session_title(CLAUDE, "  Fix the build \n"),
            "claude · Fix the build"
        );
        assert_eq!(format_session_title(CLAUDE, " \u{feff}"), "claude");
        assert_eq!(format_session_title(PI, "\u{85}x"), "pi · \u{85}x");
    }

    #[test]
    fn shows_a_title_without_its_harness_prefix() {
        assert_eq!(
            session_display_title("claude · Fix the build", CLAUDE, "Claude Code"),
            "Fix the build"
        );
        assert_eq!(
            session_display_title("Claude Code", CLAUDE, "Claude Code"),
            NEW_SESSION_TITLE
        );
        assert_eq!(session_display_title("pi", PI, "Pi"), NEW_SESSION_TITLE);
        assert_eq!(
            session_display_title("pi · Other", CLAUDE, "Claude Code"),
            "pi · Other"
        );
    }
}
