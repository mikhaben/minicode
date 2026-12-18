use super::*;

impl SessionView {
    pub(super) fn scroll_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let modifiers = event.keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform || modifiers.function {
            return;
        }
        let state = self.transcript.feed().state();
        let viewport = state.viewport_bounds().size.height;
        let line = window.line_height();
        let distance = match (event.keystroke.key.as_str(), modifiers.shift) {
            ("up", false) => -line,
            ("down", false) => line,
            ("pageup", false) | ("space", true) => -viewport,
            ("pagedown" | "space", false) => viewport,
            ("home", false) => {
                state.set_follow_mode(gpui::FollowMode::Normal);
                state.scroll_to(gpui::ListOffset {
                    item_ix: 0,
                    offset_in_item: px(0.),
                });
                self.transcript.feed().resume_at_end();
                self.scrolled(cx);
                cx.notify();
                cx.stop_propagation();
                return;
            }
            ("end", false) => state.max_offset_for_scrollbar().y,
            _ => return,
        };
        state.scroll_by(distance);
        self.transcript.feed().resume_at_end();
        self.scrolled(cx);
        cx.notify();
        cx.stop_propagation();
    }
}
