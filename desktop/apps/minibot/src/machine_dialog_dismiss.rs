use gpui::Context;

use crate::machines::MachinesPage;

impl MachinesPage {
    pub fn dismiss_dialog(&mut self, cx: &mut Context<Self>) -> bool {
        let dismissed = self.dialog.take().is_some();
        if dismissed {
            cx.notify();
        }
        dismissed
    }
}
