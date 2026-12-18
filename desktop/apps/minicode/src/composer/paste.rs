use gpui::{Context, Focusable, Window};

use super::{Composer, composer_files};

impl Composer {
    pub fn paste(&mut self, cx: &mut Context<Self>) -> bool {
        if let Some(input) = self.in_composer_queue_input(cx) {
            return input.update(cx, |input, cx| input.paste(cx));
        }
        if self.actions_locked() {
            return false;
        }
        let (files, text) = composer_files::pasted(cx);
        if files.is_empty() && text.is_none() {
            return false;
        }
        self.add(files, cx);
        if let Some(text) = text {
            self.field
                .update(cx, |field, cx| field.insert_text(&text, cx));
        }
        true
    }

    pub(super) fn paste_shortcut(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        let typing_elsewhere = !self.field.focus_handle(cx).is_focused(window);
        if typing_elsewhere && composer_files::pasted(cx).0.is_empty() {
            return false;
        }
        self.paste(cx)
    }
}
