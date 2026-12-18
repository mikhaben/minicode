use gpui::{Context, KeyDownEvent, KeystrokeEvent, Subscription, Window};

use super::Workspace;

impl Workspace {
    pub(super) fn note_key_down(&mut self, event: &KeyDownEvent) {
        self.escape_held = event.is_held;
    }

    pub(super) fn escape_stop_hooks(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> [Subscription; 2] {
        let attached = window.window_handle();
        [
            cx.observe_keystrokes(move |workspace, event, window, cx| {
                if window.window_handle() == attached {
                    workspace.unclaimed_escape(event, window, cx);
                }
            }),
            cx.observe_window_activation(window, |workspace, window, cx| {
                if !window.is_window_active() {
                    workspace.disarm_escape_stop(cx);
                }
            }),
        ]
    }

    fn unclaimed_escape(
        &mut self,
        event: &KeystrokeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let stroke = &event.keystroke;
        if event.action.is_some()
            || stroke.key != "escape"
            || stroke.modifiers.modified()
            || self.escape_held
            || !self.deck_shown()
        {
            return;
        }
        let Some(view) = &self.open else {
            return;
        };
        let composer = view.read(cx).composer().clone();
        composer.update(cx, |composer, cx| composer.unclaimed_escape(window, cx));
    }

    fn disarm_escape_stop(&mut self, cx: &mut Context<Self>) {
        let Some(view) = &self.open else {
            return;
        };
        let composer = view.read(cx).composer().clone();
        composer.update(cx, |composer, cx| composer.disarm_escape_stop(cx));
    }
}
