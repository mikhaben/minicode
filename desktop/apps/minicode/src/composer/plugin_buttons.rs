use gpui::{AnyElement, App, Context, Entity, Focusable, Subscription, div, prelude::*, px};
use minicode_connection::minicode_protocol::plugins::PluginSlot;
use minicode_theme::Theme;

use super::Composer;
use super::workspace::{BUBBLE_HEIGHT, BUBBLE_PAD, bubble_glass};
use crate::machine::Machine;
use crate::plugin_buttons::PluginButtons;

pub(super) struct ButtonRow {
    buttons: Entity<PluginButtons>,
    _changed: Subscription,
}

impl ButtonRow {
    pub(super) fn new(machine: &Machine, cx: &mut Context<Composer>) -> Self {
        let composer = cx.weak_entity();
        let buttons = PluginButtons::new(
            &machine.machines,
            PluginSlot::ComposerActions,
            move |_| composer.upgrade(),
            cx,
        );
        Self {
            _changed: cx.observe(&buttons, |_, _, cx| cx.notify()),
            buttons,
        }
    }
}

impl Composer {
    pub(crate) fn can_paste(&self, cx: &App) -> bool {
        self.in_composer_queue_input(cx).map_or_else(
            || !self.actions_locked(),
            |input| !input.read(cx).actions_locked(),
        )
    }

    pub(crate) fn paste_and_focus(&mut self, cx: &mut Context<Self>) {
        if self.can_paste(cx) {
            self.paste(cx);
            self.focus_soon(self.focus_handle(cx), cx);
        }
    }

    pub(super) fn render_plugin_buttons(&self, theme: &Theme, cx: &App) -> Option<AnyElement> {
        let buttons = &self.plugin_buttons.buttons;
        if self.queued_editor.is_some() || buttons.read(cx).is_empty(cx) {
            return None;
        }
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .h(px(BUBBLE_HEIGHT))
                .px(px(BUBBLE_PAD))
                .map(|row| bubble_glass(row, theme, cx))
                .child(buttons.clone())
                .into_any_element(),
        )
    }
}
