use super::catalog::{PickerKind, PickerSkill};
use minicode_kernel::js_space;

pub struct AppCommand {
    pub name: &'static str,
    pub description: &'static str,
}

pub const OBJECTIVE_COMMAND: AppCommand = AppCommand {
    name: "objective",
    description: "Keep a goal or instruction in context",
};
pub const SESSION_FOLDER_COMMAND: AppCommand = AppCommand {
    name: "add-to-folder",
    description: "Place this session in an existing or new sidebar folder.",
};
pub const MCP_COMMAND: AppCommand = AppCommand {
    name: "mcp",
    description: "Find an MCP server for this message.",
};
pub const DRAFT_COMMAND: AppCommand = AppCommand {
    name: "draft",
    description: "Save this message without starting the agent.",
};
pub const OPERATOR_COMMAND: AppCommand = AppCommand {
    name: "operator",
    description: "Every project and session on this machine.",
};
pub const COMPACT_COMMAND: AppCommand = AppCommand {
    name: "compact",
    description: "Summarize older conversation context to free space.",
};

pub const RESERVED_COMMANDS: [&str; 6] = [
    COMPACT_COMMAND.name,
    SESSION_FOLDER_COMMAND.name,
    MCP_COMMAND.name,
    DRAFT_COMMAND.name,
    OPERATOR_COMMAND.name,
    OBJECTIVE_COMMAND.name,
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AppCommandGate {
    pub objectives: bool,
    pub save_draft: bool,
    pub operator: bool,
    pub compact: bool,
}

pub fn can_compact(harness: &str) -> bool {
    harness != "antigravity"
}

impl AppCommand {
    pub fn skill(&self) -> PickerSkill {
        PickerSkill {
            name: self.name.to_owned(),
            description: self.description.to_owned(),
            invocation: self.name.to_owned(),
            kind: PickerKind::App,
        }
    }
}

pub fn app_commands(gate: AppCommandGate) -> Vec<PickerSkill> {
    [
        gate.objectives.then_some(&OBJECTIVE_COMMAND),
        Some(&SESSION_FOLDER_COMMAND),
        Some(&MCP_COMMAND),
        gate.save_draft.then_some(&DRAFT_COMMAND),
        gate.operator.then_some(&OPERATOR_COMMAND),
        gate.compact.then_some(&COMPACT_COMMAND),
    ]
    .into_iter()
    .flatten()
    .map(AppCommand::skill)
    .collect()
}

fn leading_command<'t>(text: &'t str, name: &str) -> Option<&'t str> {
    let rest = text.trim_start_matches(js_space).strip_prefix('/')?;
    let head = rest.get(..name.len())?;
    if !head.eq_ignore_ascii_case(name) {
        return None;
    }
    let after = &rest[name.len()..];
    (after.is_empty() || after.starts_with(js_space)).then_some(after)
}

pub fn is_compact_command(text: &str) -> bool {
    leading_command(text, COMPACT_COMMAND.name)
        .is_some_and(|after| after.trim_matches(js_space).is_empty())
}

pub fn consume_draft_command(text: &str) -> Option<&str> {
    leading_command(text, DRAFT_COMMAND.name).map(|after| after.trim_start_matches(js_space))
}

pub fn is_mcp_command(text: &str) -> bool {
    leading_command(text, MCP_COMMAND.name)
        .is_some_and(|after| after.trim_matches(js_space).is_empty())
}

pub fn is_operator_command(text: &str) -> bool {
    leading_command(text, OPERATOR_COMMAND.name)
        .is_some_and(|after| after.trim_matches(js_space).is_empty())
}

pub fn consume_objective_command(text: &str) -> Option<&str> {
    leading_command(text, OBJECTIVE_COMMAND.name).map(|after| after.trim_start_matches(js_space))
}

pub fn consume_session_folder_command(text: &str) -> Option<&str> {
    leading_command(text, SESSION_FOLDER_COMMAND.name)
        .map(|after| after.trim_start_matches(js_space))
}

pub fn opens_session_folder_on_space(text: &str, caret_at_end: bool) -> bool {
    caret_at_end && leading_command(text, SESSION_FOLDER_COMMAND.name) == Some("")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_commands_follow_the_composer_s_order_and_hide_what_the_session_cannot_do() {
        let names = |gate| {
            app_commands(gate)
                .into_iter()
                .map(|skill| skill.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(names(AppCommandGate::default()), ["add-to-folder", "mcp"]);
        assert_eq!(
            names(AppCommandGate {
                objectives: true,
                save_draft: true,
                operator: true,
                compact: true,
            }),
            [
                "objective",
                "add-to-folder",
                "mcp",
                "draft",
                "operator",
                "compact"
            ]
        );
    }

    #[test]
    fn compact_is_only_the_whole_message() {
        assert!(is_compact_command("/compact"));
        assert!(is_compact_command("  /COMPACT \n"));
        assert!(!is_compact_command("/compact now"));
        assert!(!is_compact_command("/compacted"));
        assert!(!is_compact_command("please /compact"));
        assert!(is_mcp_command(" /MCP "));
        assert!(!is_mcp_command("/mcp github"));
    }

    #[test]
    fn operator_is_only_the_whole_message_and_objective_keeps_what_follows() {
        assert!(is_operator_command(" /Operator \n"));
        assert!(!is_operator_command("/operator please"));
        assert!(!is_operator_command("/operators"));
        assert_eq!(
            consume_objective_command("/objective  Ship the rail\nthen test"),
            Some("Ship the rail\nthen test")
        );
        assert_eq!(consume_objective_command("/OBJECTIVE"), Some(""));
        assert_eq!(consume_objective_command("/objectives x"), None);
        assert_eq!(consume_objective_command("do /objective x"), None);
    }

    #[test]
    fn a_leading_draft_command_gives_back_the_message_after_it() {
        assert_eq!(consume_draft_command("/draft ship it"), Some("ship it"));
        assert_eq!(consume_draft_command("  /Draft\n\nlines"), Some("lines"));
        assert_eq!(consume_draft_command("/draft"), Some(""));
        assert_eq!(consume_draft_command("/drafts ship"), None);
        assert_eq!(consume_draft_command("ship /draft"), None);
        assert_eq!(consume_draft_command("/dráft"), None);
    }

    #[test]
    fn the_folder_command_leads_the_message_and_a_space_right_after_it_opens_the_picker() {
        assert_eq!(
            consume_session_folder_command("/add-to-folder fix it"),
            Some("fix it")
        );
        assert_eq!(consume_session_folder_command(" /ADD-TO-FOLDER"), Some(""));
        assert_eq!(consume_session_folder_command("/add-to-folders"), None);
        assert!(opens_session_folder_on_space("/add-to-folder", true));
        assert!(!opens_session_folder_on_space("/add-to-folder", false));
        assert!(!opens_session_folder_on_space("/add-to-folder ", true));
        assert!(!opens_session_folder_on_space("x /add-to-folder", true));
    }
}
