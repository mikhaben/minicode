use gpui::{AnyWindowHandle, Context, Subscription};
use minibot_native::settings::layers::dismiss_page_dialog;

use super::SettingsHost;

impl SettingsHost {
    fn escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.pending_switch.take().is_some() {
            cx.notify();
            return true;
        }
        let dismissed = match (&self.screen, &self.bare) {
            (Some(screen), _) => screen.update(cx, |screen, cx| screen.dismiss_top(cx)),
            (None, Some(bare)) => dismiss_page_dialog(bare, cx),
            (None, None) => return false,
        };
        if !dismissed {
            self.close();
        }
        cx.notify();
        true
    }
}

pub(super) fn owns_escape(window: AnyWindowHandle, cx: &mut Context<SettingsHost>) -> Subscription {
    let host = cx.weak_entity();
    cx.intercept_keystrokes(move |event, shown, cx| {
        if shown.window_handle() != window
            || event.keystroke.key != "escape"
            || event.keystroke.modifiers.modified()
        {
            return;
        }
        if host.update(cx, |host, cx| host.escape(cx)).unwrap_or(false) {
            cx.stop_propagation();
        }
    })
}
