use gpui::Context;

use super::Routines;

impl Routines {
    pub fn has_dialog(&self) -> bool {
        self.editor
            .as_ref()
            .is_some_and(|editor| editor.wheel.is_some() || editor.confirm_delete)
    }

    pub fn dismiss_dialog(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(editor) = &mut self.editor else {
            return false;
        };
        let dismissed = editor.wheel.take().is_some()
            || editor.choosing.take().is_some()
            || std::mem::take(&mut editor.confirm_delete);
        if dismissed {
            cx.notify();
        }
        dismissed
    }
}
