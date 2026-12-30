use std::collections::HashSet;

use serde_json::Value;

use super::commands;
use super::policy::{AUTO_CLI_HINT, LEFT_AUTO_CLI_HINT, instructions_for};
use super::session_parts::{attachment_block, separated_prefix, text};
use minicode_harness::api::{HarnessError, SteerInput, TurnInput};
use minicode_harness::shared::objectives::Delivery;
use minicode_protocol::sessions::RuntimeMode;

pub(super) struct Running {
    pub(super) instructions: Option<String>,
    pub(super) instructions_due: bool,
    pub(super) has_cli: bool,
    pub(super) auto_cli_hint_active: bool,
}

pub(super) struct PreparedPrompt {
    pub(super) blocks: Vec<Value>,
    pub(super) sent_instructions: bool,
    pub(super) auto_cli_hint_active: Option<bool>,
}

pub(super) fn build_prompt(
    running: &Running,
    image: bool,
    known: Option<&HashSet<String>>,
    input: &TurnInput,
    delivery: Option<&Delivery>,
) -> Result<PreparedPrompt, HarnessError> {
    let mut blocks = Vec::new();
    let mut sent_instructions = false;
    let mut auto_cli_hint_active = None;
    let bare_command = commands::is_bare_slash_command(&input.text) && input.attachments.is_empty();
    if !bare_command {
        let in_auto = input.config.runtime_mode == RuntimeMode::Auto;
        if running.instructions_due {
            if let Some(instructions) = instructions_for(
                running.instructions.as_deref(),
                running.has_cli,
                input.config.runtime_mode,
            ) {
                let safe = commands::neutralize_text(&instructions, known);
                blocks.push(text(&separated_prefix(&safe)));
            }
            sent_instructions = true;
            auto_cli_hint_active = Some(running.has_cli && in_auto);
        } else if running.has_cli && in_auto && !running.auto_cli_hint_active {
            blocks.push(text(&separated_prefix(AUTO_CLI_HINT)));
            auto_cli_hint_active = Some(true);
        } else if running.has_cli && !in_auto && running.auto_cli_hint_active {
            blocks.push(text(&separated_prefix(LEFT_AUTO_CLI_HINT)));
            auto_cli_hint_active = Some(false);
        }
    }
    if let Some(delivery) = delivery {
        let safe = commands::neutralize_text(&delivery.text, known);
        blocks.push(text(&separated_prefix(&safe)));
    }
    for attachment in &input.attachments {
        blocks.push(attachment_block(attachment, image, known)?);
    }
    let body = if input.text.trim().is_empty() && !input.attachments.is_empty() {
        minicode_harness::shared::attachments::ATTACHMENT_ONLY_PROMPT.to_owned()
    } else {
        commands::neutralize_prompt_text(&input.text, known)
    };
    blocks.push(text(&body));
    Ok(PreparedPrompt {
        blocks,
        sent_instructions,
        auto_cli_hint_active,
    })
}

pub(super) fn build_steer_blocks(
    image: bool,
    known: Option<&HashSet<String>>,
    input: &SteerInput,
) -> Result<Vec<Value>, HarnessError> {
    let mut blocks = Vec::new();
    for attachment in &input.attachments {
        blocks.push(attachment_block(attachment, image, known)?);
    }
    let body = if input.text.trim().is_empty() && !input.attachments.is_empty() {
        minicode_harness::shared::attachments::ATTACHMENT_ONLY_PROMPT.to_owned()
    } else {
        commands::neutralize_prompt_text(&input.text, known)
    };
    blocks.push(text(&body));
    Ok(blocks)
}
