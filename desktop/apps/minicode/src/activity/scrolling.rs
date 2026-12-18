use super::*;

pub(super) fn live_key(scroll: &LiveScroll, event: &gpui::KeyDownEvent, line: Pixels) -> bool {
    let modifiers = event.keystroke.modifiers;
    if modifiers.control || modifiers.alt || modifiers.platform || modifiers.function {
        return false;
    }
    let page = scroll.handle.bounds().size.height;
    let delta = match (event.keystroke.key.as_str(), modifiers.shift) {
        ("up", false) => line,
        ("down", false) => -line,
        ("pageup", false) | ("space", true) => page,
        ("pagedown" | "space", false) => -page,
        ("home", false) => scroll.handle.max_offset().y,
        ("end", false) => -scroll.handle.max_offset().y,
        _ => return false,
    };
    live_wheel(&scroll.handle, &scroll.following, delta)
}
