use gpui::{AnyElement, Context, Role, Window, div, prelude::*, px};
use minicode_app_client::rules::composer_action::ComposerPrimaryAction;
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::a11y::Named;
use minicode_ui::focus::TracksButton;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::tooltip::tooltip;
use minicode_ui::{focus, theme};

use super::{ACTION_SIZE, Composer, SEND_ICON, TOOLBAR_GAP};

const SEND_STROKE: f32 = 2.25;

pub(crate) fn send_glyph(ink: gpui::Hsla) -> Icon {
    Icon::new(HugeIcon::ArrowUp, px(SEND_ICON), ink).stroke(SEND_STROKE)
}

impl Composer {
    pub fn locked(&self) -> bool {
        self.uploading
            || self.loading
            || self.switching_worktree.is_some()
            || self
                .draft_workspace
                .as_ref()
                .is_some_and(super::draft_workspace::DraftWorkspace::changing)
    }

    pub fn await_connection(&mut self, cx: &mut Context<Self>) {
        if !self.awaiting_session {
            self.awaiting_session = true;
            self.sync_lock(cx);
        }
    }

    pub(super) fn sync_lock(&mut self, cx: &mut Context<Self>) {
        let locked = self.locked() && !(self.awaiting_session && self.waiting_message.is_none());
        self.field
            .update(cx, |field, cx| field.set_disabled(locked, cx));
        self.sync_workspace_enabled(cx);
        cx.notify();
    }

    pub(super) fn render_action(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = *theme(cx);
        let action = self.primary_action(cx);
        let confirming = self.stop_feedback(cx).is_some();
        match action {
            ComposerPrimaryAction::Undo => self
                .render_undo(&theme, window, cx)
                .unwrap_or_else(|| self.render_send(false, window, cx)),
            _ if confirming && !self.has_value(cx) => self.render_stop(&theme, window, cx),
            ComposerPrimaryAction::Stop => self.render_stop(&theme, window, cx),
            ComposerPrimaryAction::DisabledSend => self.render_send(false, window, cx),
            ComposerPrimaryAction::Send if confirming || self.busy || self.stops_all() => div()
                .flex()
                .items_center()
                .gap(px(TOOLBAR_GAP))
                .when(confirming || self.is_armed(cx), |pair| {
                    pair.child(self.render_stop(&theme, window, cx))
                })
                .child(self.render_send(true, window, cx))
                .into_any_element(),
            ComposerPrimaryAction::Send => {
                let enabled = self.has_value(cx);
                self.render_send(enabled, window, cx)
            }
        }
    }

    fn render_send(
        &self,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *theme(cx);
        let id = "composer-send";
        let (fill, ink) = if enabled {
            (theme.accent, theme.on_accent)
        } else {
            (theme.accent_off, theme.on_accent_off)
        };
        let button = div()
            .id(id)
            .debug_selector(|| "composer-send".to_owned())
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(ACTION_SIZE))
            .rounded_full()
            .bg(fill)
            .named(Role::Button, self.send_label(cx))
            .tooltip(tooltip(self.send_label(cx)))
            .child(send_glyph(ink));
        if !enabled {
            return button.into_any_element();
        }
        let focus = focus::tab_stop(id, window, cx);
        let ring = focus
            .is_focus_visible(window)
            .then(|| focus::ring(RADIUS_DESKTOP.pill, px(0.), theme.accent));
        let hover = theme.accent_hover;
        button
            .track_button(&focus)
            .children(ring)
            .hover(move |style| style.bg(hover))
            .on_click(cx.listener(|composer, _, _, cx| composer.send(false, cx)))
            .into_any_element()
    }
}
