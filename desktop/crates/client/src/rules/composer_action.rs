#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ComposerPrimaryInput {
    pub undo_pending: bool,
    pub disabled: bool,
    pub send_disabled: bool,
    pub busy: bool,
    pub waiting: bool,
    pub has_value: bool,
    pub allow_busy_submit: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComposerPrimaryAction {
    Undo,
    DisabledSend,
    Send,
    Stop,
}

impl ComposerPrimaryAction {
    pub fn as_str(self) -> &'static str {
        match self {
            ComposerPrimaryAction::Undo => "undo",
            ComposerPrimaryAction::DisabledSend => "disabled-send",
            ComposerPrimaryAction::Send => "send",
            ComposerPrimaryAction::Stop => "stop",
        }
    }
}

pub fn composer_primary_action(input: ComposerPrimaryInput) -> ComposerPrimaryAction {
    if input.undo_pending {
        return ComposerPrimaryAction::Undo;
    }
    if input.disabled || (input.send_disabled && !input.busy && !input.waiting) {
        return ComposerPrimaryAction::DisabledSend;
    }
    if input.busy || input.waiting {
        let can_send =
            input.has_value && !input.send_disabled && (!input.busy || input.allow_busy_submit);
        return if can_send {
            ComposerPrimaryAction::Send
        } else {
            ComposerPrimaryAction::Stop
        };
    }
    ComposerPrimaryAction::Send
}
