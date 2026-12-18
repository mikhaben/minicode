use gpui::{AnyWindowHandle, App, Context, FocusHandle, Window};

use super::Composer;

impl Composer {
    pub(super) fn drawn_in(&mut self, window: AnyWindowHandle) {
        self.window = Some(window);
    }

    pub fn set_editing(&mut self, editing: bool, cx: &mut Context<Self>) {
        if self.editing != editing {
            self.editing = editing;
            self.sync_unfocused_placeholder(cx);
            cx.notify();
        }
    }

    pub fn is_editing(&self) -> bool {
        self.editing
    }

    pub(crate) fn set_focus_chat_hint(&mut self, show: bool, cx: &mut Context<Self>) {
        if self.focus_chat_hint != show {
            self.focus_chat_hint = show;
            self.sync_unfocused_placeholder(cx);
        }
    }

    pub(super) fn sync_unfocused_placeholder(&mut self, cx: &mut Context<Self>) {
        let hint = (self.focus_chat_hint
            && self.queued_editor.is_none()
            && !self.editing
            && !self.holding())
        .then(|| crate::shortcuts::focus_chat_placeholder(cx))
        .flatten();
        self.field
            .update(cx, |field, cx| field.set_unfocused_placeholder(hint, cx));
    }

    pub(crate) fn blocks_focus_chat(&self, cx: &App) -> bool {
        if self.viewing.is_some()
            || self.plus_open
            || self.overlay_blocks_escape(cx)
            || self.holding()
            || self.stop_all_open()
            || self.operator.confirming()
            || self.objective_editor().is_some()
        {
            return true;
        }
        match self.in_composer_queue_input(cx) {
            Some(input) => input.read(cx).field().read(cx).is_disabled(),
            None => self.field.read(cx).is_disabled(),
        }
    }

    pub(super) fn focus_soon(&self, focus: FocusHandle, cx: &mut Context<Self>) {
        self.soon(move |window, cx| window.focus(&focus, cx), cx);
    }

    pub(super) fn soon(
        &self,
        run: impl FnOnce(&mut Window, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(window) = self.window else {
            return;
        };
        cx.defer(move |cx| {
            let _closed = window.update(cx, |_, window, cx| run(window, cx));
        });
    }
}
