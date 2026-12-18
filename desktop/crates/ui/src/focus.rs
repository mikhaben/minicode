use gpui::{
    App, Div, ElementId, FocusHandle, Hsla, InteractiveElement, IntoElement, KeyDownEvent,
    Modifiers, MouseDownEvent, Outline, Pixels, Stateful, Styled, Window, div, px,
};
use minicode_theme::{MiniTokens, Theme};

pub const RING_WIDTH: Pixels = px(2.);

pub fn minibot_outline(tokens: &MiniTokens) -> Outline {
    Outline {
        width: px(2.5),
        offset: px(2.),
        color: tokens.accent,
    }
}

pub fn minicode_outline(theme: &Theme) -> Outline {
    Outline {
        width: RING_WIDTH,
        offset: px(0.),
        color: theme.accent,
    }
}

pub trait ButtonStop {
    fn button_stop(self) -> Self;
}

impl<E: InteractiveElement + Styled> ButtonStop for E {
    fn button_stop(self) -> Self {
        self.tab_index(0)
            .cursor_pointer()
            .on_any_mouse_down(keep_focus_on_mouse_press_as_webkit_buttons_do)
    }
}

pub trait Reachable {
    fn reachable(self, ring: Outline) -> Self;
}

impl Reachable for Stateful<Div> {
    fn reachable(self, ring: Outline) -> Self {
        self.button_stop()
            .focus_visible(move |style| style.outline(ring.width, ring.offset, ring.color))
    }
}

#[derive(Clone)]
pub struct ButtonFocus(FocusHandle);

impl ButtonFocus {
    pub fn new(cx: &mut App) -> Self {
        Self(cx.focus_handle().tab_stop(true))
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.0, cx);
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.0.is_focused(window)
    }

    pub fn is_focus_visible(&self, window: &Window) -> bool {
        is_focus_visible(&self.0, window)
    }

    pub fn contains_focused(&self, window: &Window, cx: &App) -> bool {
        self.0.contains_focused(window, cx)
    }
}

pub trait TracksButton {
    fn track_button(self, focus: &ButtonFocus) -> Self;
    fn track_div_stop(self, focus: &ButtonFocus) -> Self;
}

impl<E: InteractiveElement + Styled> TracksButton for E {
    fn track_button(self, focus: &ButtonFocus) -> Self {
        self.track_focus(&focus.0)
            .cursor_pointer()
            .on_any_mouse_down(keep_focus_on_mouse_press_as_webkit_buttons_do)
    }

    fn track_div_stop(self, focus: &ButtonFocus) -> Self {
        self.track_focus(&focus.0)
    }
}

fn keep_focus_on_mouse_press_as_webkit_buttons_do(
    _: &MouseDownEvent,
    window: &mut Window,
    _: &mut App,
) {
    if window.focus_is_drawn() {
        window.prevent_default();
    }
}

pub fn tab_stop(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> ButtonFocus {
    window
        .use_keyed_state(id, cx, |_, cx| ButtonFocus::new(cx))
        .read(cx)
        .clone()
}

#[derive(Clone, Copy)]
enum Step {
    Next,
    Previous,
}

fn step_of(event: &KeyDownEvent) -> Option<Step> {
    let keystroke = &event.keystroke;
    if keystroke.key != "tab" {
        return None;
    }
    if keystroke.modifiers == Modifiers::none() {
        Some(Step::Next)
    } else if keystroke.modifiers == Modifiers::shift() {
        Some(Step::Previous)
    } else {
        None
    }
}

fn take(step: Step, window: &mut Window, cx: &mut App) {
    match step {
        Step::Next => window.focus_next(cx),
        Step::Previous => window.focus_prev(cx),
    }
}

pub fn traverse(event: &KeyDownEvent, window: &mut Window, cx: &mut App) {
    let Some(step) = step_of(event) else {
        return;
    };
    take(step, window, cx);
    cx.stop_propagation();
}

pub fn trap(container: FocusHandle) -> impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static {
    move |event, window, cx| {
        let Some(step) = step_of(event) else {
            return;
        };
        cx.stop_propagation();
        let start = window.focused(cx);
        let mut passed: Vec<FocusHandle> = Vec::new();
        loop {
            take(step, window, cx);
            let Some(now) = window.focused(cx) else {
                break;
            };
            if container.contains_focused(window, cx) {
                return;
            }
            if passed.contains(&now) {
                break;
            }
            passed.push(now);
        }
        if let Some(start) = start {
            window.focus(&start, cx);
        }
    }
}

pub fn trapped(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> Div {
    let container = window
        .use_keyed_state(id, cx, |_, cx| cx.focus_handle())
        .read(cx)
        .clone();
    div().track_focus(&container).on_key_down(trap(container))
}

pub fn is_focus_visible(handle: &FocusHandle, window: &Window) -> bool {
    handle.is_focused(window) && window.last_input_was_keyboard()
}

pub fn ring(radius: Pixels, offset: Pixels, color: Hsla) -> impl IntoElement {
    let outset = -(offset + RING_WIDTH);
    div()
        .absolute()
        .top(outset)
        .left(outset)
        .right(outset)
        .bottom(outset)
        .rounded(radius + offset + RING_WIDTH)
        .border(RING_WIDTH)
        .border_color(color)
}

#[cfg(test)]
mod tests {
    use gpui::{CursorStyle, TestAppContext};

    use super::*;

    fn pointer(mut element: impl Styled) -> Option<CursorStyle> {
        element.style().mouse_cursor
    }

    #[gpui::test]
    fn every_button_like_focus_stop_shows_the_pointing_hand(cx: &mut TestAppContext) {
        let ring = Outline {
            width: RING_WIDTH,
            offset: px(0.),
            color: Hsla::default(),
        };
        let hand = Some(CursorStyle::PointingHand);
        assert_eq!(pointer(div().id("reachable").reachable(ring)), hand);
        assert_eq!(pointer(div().id("stop").button_stop()), hand);
        let focus = cx.update(ButtonFocus::new);
        assert_eq!(pointer(div().id("tracked").track_button(&focus)), hand);
        assert_eq!(
            pointer(div().id("field").track_div_stop(&focus)),
            None,
            "a text-like stop keeps its own cursor"
        );
    }
}
