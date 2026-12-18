use gpui::{AnyElement, App, Context, Focusable};
use minicode_app_client::rules::app_commands::{DRAFT_COMMAND, consume_draft_command};
use minicode_theme::Theme;
use minicode_ui::field::Selection;
use minicode_ui::icon::HugeIcon;

use super::Composer;
use super::mode_pill::{ModeLook, ModePill};
use crate::composer_files::{PlusRow, plus_row};

pub const DRAFT_ROW: &str = "composer-plus-draft";
pub const DRAFT_PILL: &str = "composer-draft-pill";
pub const SAVE_DRAFT: &str = "Save draft";
pub const SEND: &str = "Send";
const DRAFT: &str = "Draft";
const DRAFT_DETAIL: &str = "Save this message without starting the agent";
const TURN_OFF_DRAFT: &str = "Turn off Draft mode";

#[derive(Default)]
pub(super) struct DraftMode {
    offered: bool,
    selected: bool,
}

pub fn leading_mode(text: &str) -> Option<&str> {
    let name = text.strip_prefix('/')?;
    let end = name
        .find(|char: char| !char.is_ascii_lowercase())
        .unwrap_or(name.len());
    let rest = &name[end..];
    (end > 0 && rest.chars().next().is_none_or(char::is_whitespace)).then(|| &name[..end])
}

pub fn without_leading_mode(text: &str) -> String {
    let Some(name) = leading_mode(text) else {
        return text.to_owned();
    };
    let rest = &text[1 + name.len()..];
    let mut chars = rest.chars();
    match chars.next() {
        Some(first) if first.is_whitespace() => chars.as_str().to_owned(),
        _ => rest.to_owned(),
    }
}

impl Composer {
    pub(super) fn offer_draft(&mut self, offered: bool) {
        self.draft_mode.offered = offered;
        if !offered {
            self.draft_mode.selected = false;
        }
    }

    fn leading_draft(&self, cx: &App) -> bool {
        self.draft_mode.offered
            && leading_mode(self.field.read(cx).text()) == Some(DRAFT_COMMAND.name)
    }

    pub fn draft_active(&self, cx: &App) -> bool {
        self.draft_mode.offered && (self.draft_mode.selected || self.leading_draft(cx))
    }

    pub(crate) fn draft_selected(&self) -> bool {
        self.draft_mode.selected
    }

    pub(super) fn draft_rest<'a>(&self, text: &'a str) -> Option<&'a str> {
        if !self.draft_mode.offered {
            return None;
        }
        consume_draft_command(text).or(self.draft_mode.selected.then_some(text))
    }

    pub fn saved_draft(&mut self, cx: &mut Context<Self>) {
        self.draft_mode.selected = false;
        self.clear(cx);
    }

    pub fn send_label(&self, cx: &App) -> &'static str {
        if self.draft_active(cx) {
            SAVE_DRAFT
        } else {
            SEND
        }
    }

    fn clear_leading_draft(&mut self, cx: &mut Context<Self>) {
        if !self.leading_draft(cx) {
            return;
        }
        let text = without_leading_mode(self.field.read(cx).text());
        self.field.update(cx, |field, cx| {
            field.set_text(text, cx);
            field.select(Selection::caret(0), cx);
        });
    }

    pub(crate) fn set_draft_mode(&mut self, on: bool, cx: &mut Context<Self>) {
        self.draft_mode.selected = on;
        if !on {
            self.clear_leading_draft(cx);
        }
        self.focus_soon(self.field.focus_handle(cx), cx);
        cx.notify();
    }

    pub(super) fn draft_plus_row(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.draft_mode.offered {
            return None;
        }
        let active = self.draft_active(cx);
        let composer = cx.entity().downgrade();
        Some(plus_row(
            PlusRow {
                id: DRAFT_ROW,
                icon: HugeIcon::CircleDashed,
                icon_ink: theme.text_tertiary,
                label: DRAFT,
                detail: DRAFT_DETAIL,
                checked: active,
            },
            theme,
            move |_, cx| {
                let _gone = composer.update(cx, |composer, cx| {
                    composer.plus_open = false;
                    composer.set_draft_mode(!active, cx);
                });
            },
        ))
    }

    pub(super) fn render_draft_pill(&self, cx: &mut Context<Self>) -> Option<ModePill> {
        if !self.draft_active(cx) {
            return None;
        }
        let composer = cx.entity().downgrade();
        Some(ModePill::new(
            DRAFT_PILL,
            HugeIcon::CircleDashed,
            DRAFT,
            TURN_OFF_DRAFT,
            ModeLook::Dashed,
            move |_, cx| {
                let _gone = composer.update(cx, |composer, cx| composer.set_draft_mode(false, cx));
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mode_leads_only_at_the_very_start_and_ends_at_a_space_or_the_end() {
        assert_eq!(leading_mode("/draft"), Some("draft"));
        assert_eq!(leading_mode("/draft keep"), Some("draft"));
        assert_eq!(leading_mode(" /draft"), None);
        assert_eq!(leading_mode("/drafts"), Some("drafts"));
        assert_eq!(leading_mode("/draft-x"), None);
        assert_eq!(leading_mode("/Draft"), None);
    }

    #[test]
    fn clearing_a_mode_drops_its_command_and_one_following_space() {
        assert_eq!(without_leading_mode("/draft  keep"), " keep");
        assert_eq!(without_leading_mode("/draft\nkeep"), "keep");
        assert_eq!(without_leading_mode("/draft"), "");
        assert_eq!(without_leading_mode("keep /draft"), "keep /draft");
    }
}
