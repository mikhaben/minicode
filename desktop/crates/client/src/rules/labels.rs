use minicode_protocol::HarnessId;
use minicode_protocol::sessions::RuntimeMode;

pub fn harness_title(harness: &HarnessId) -> Option<&'static str> {
    harness_metadata(harness.as_str()).map(|metadata| metadata.0)
}

pub fn cli_installation_guide(harness: &str) -> Option<&'static str> {
    harness_metadata(harness).map(|metadata| metadata.1)
}

fn harness_metadata(harness: &str) -> Option<(&'static str, &'static str)> {
    Some(match harness {
        "claude" => (
            "Claude Code",
            "https://code.claude.com/docs/en/setup#install-claude-code",
        ),
        "codex" => ("Codex", "https://learn.chatgpt.com/docs/codex/cli"),
        "opencode" => ("OpenCode", "https://opencode.ai/docs/"),
        "pi" => ("Pi", "https://docs.pi.dev/latest/quickstart"),
        "antigravity" => (
            "Antigravity",
            "https://antigravity.google/docs/getting-started?tab=cli#download-and-install",
        ),
        _ => return None,
    })
}

fn harness_session_key(harness: &str) -> &str {
    match harness {
        "claude" => "claude-code",
        known @ ("codex" | "opencode" | "pi" | "antigravity") => known,
        other => other,
    }
}

pub fn session_id_line(
    session_id: &str,
    harness: &str,
    harness_session_id: Option<&str>,
) -> String {
    match harness_session_id.filter(|id| !id.is_empty()) {
        Some(own) => format!(
            "minicode-session-id:{session_id} {}-session-id:{own}",
            harness_session_key(harness)
        ),
        None => format!("minicode-session-id:{session_id}"),
    }
}

pub fn handoff_label(from: &HarnessId, messages: u32, omitted: u32) -> String {
    let title = harness_title(from).unwrap_or(from.as_str());
    let noun = if messages == 1 { "message" } else { "messages" };
    let omitted = if omitted > 0 {
        format!(" \u{b7} {omitted} omitted")
    } else {
        String::new()
    };
    format!("Continued from {title} \u{b7} {messages} {noun}{omitted}")
}

pub fn session_display_title<'t>(title: &'t str, harness: &HarnessId) -> &'t str {
    minicode_display::session_title::session_display_title(
        title,
        *harness,
        harness_title(harness).unwrap_or(harness.as_str()),
    )
}

pub fn app_label(app: &str) -> &str {
    match app {
        "minicode" => "Minicode",
        "minibot" => "Mini",
        other => other,
    }
}

pub const RUNTIME_MODES: [RuntimeMode; 4] = [
    RuntimeMode::Supervised,
    RuntimeMode::AutoAcceptEdits,
    RuntimeMode::Auto,
    RuntimeMode::FullAccess,
];

pub fn runtime_mode_label(mode: RuntimeMode) -> &'static str {
    match mode {
        RuntimeMode::Supervised | RuntimeMode::Unknown => "Supervised",
        RuntimeMode::AutoAcceptEdits => "Auto-accept edits",
        RuntimeMode::Auto => "Auto",
        RuntimeMode::FullAccess => "Full access",
    }
}

pub fn runtime_mode_hint(mode: RuntimeMode) -> &'static str {
    match mode {
        RuntimeMode::Supervised | RuntimeMode::Unknown => "Ask before commands and file changes.",
        RuntimeMode::AutoAcceptEdits => "Auto-approve edits, ask before other actions.",
        RuntimeMode::Auto => "An AI reviewer can approve or deny actions.",
        RuntimeMode::FullAccess => {
            "Allow commands, edits, and supported MCP confirmations without prompts."
        }
    }
}
