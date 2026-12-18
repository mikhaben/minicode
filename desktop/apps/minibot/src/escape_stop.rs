use std::time::Instant;

use gpui::{
    App, Context, DispatchPhase, Entity, Global, IntoElement, KeystrokeEvent, MouseDownEvent,
    Styled, Subscription, Task, Window, canvas,
};
use minicode_app_client::rules::escape_stop::{
    ESCAPE_STOP_WINDOW, EscapeStopDecision, EscapeStopTarget, escape_stop_decision,
    same_escape_stop_turn,
};

use crate::composer::Composer;

#[derive(Default)]
pub struct EscapeStop {
    armed: Option<(EscapeStopTarget, Instant)>,
    _expiry: Option<Task<()>>,
}

impl Global for EscapeStop {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EscapeOwner<K> {
    Main,
    Side(K),
}

pub fn escape_owner<K: PartialEq + Clone>(
    tabbed: bool,
    active: Option<&K>,
    expanded: &[K],
    focused: Option<&K>,
) -> EscapeOwner<K> {
    let side = if tabbed {
        active
    } else {
        focused.filter(|focused| expanded.contains(focused))
    };
    side.map_or(EscapeOwner::Main, |key| EscapeOwner::Side(key.clone()))
}

pub fn armed(target: &EscapeStopTarget, cx: &App) -> bool {
    let now = cx.background_executor().now();
    cx.try_global::<EscapeStop>()
        .and_then(|stop| stop.armed.as_ref())
        .is_some_and(|(armed, until)| same_escape_stop_turn(armed, target) && now < *until)
}

pub fn any_armed(cx: &App) -> bool {
    cx.try_global::<EscapeStop>()
        .is_some_and(|stop| stop.armed.is_some())
}

pub fn disarm(cx: &mut App) {
    if any_armed(cx) {
        cx.set_global(EscapeStop::default());
    }
}

pub fn decide(target: &EscapeStopTarget, cx: &App) -> EscapeStopDecision {
    let armed = cx
        .try_global::<EscapeStop>()
        .and_then(|stop| stop.armed.as_ref())
        .map(|(armed, until)| (armed, *until));
    escape_stop_decision(armed, target, cx.background_executor().now())
}

pub fn arm(target: EscapeStopTarget, cx: &mut App) {
    let until = cx.background_executor().now() + ESCAPE_STOP_WINDOW;
    let expiry = cx.spawn(async move |cx| {
        cx.background_executor().timer(ESCAPE_STOP_WINDOW).await;
        cx.update(|cx| {
            let lapsed = cx
                .try_global::<EscapeStop>()
                .and_then(|stop| stop.armed.as_ref())
                .is_some_and(|(_, armed_until)| *armed_until == until);
            if lapsed {
                cx.set_global(EscapeStop::default());
            }
        });
    });
    cx.set_global(EscapeStop {
        armed: Some((target, until)),
        _expiry: Some(expiry),
    });
}

fn plain_escape(event: &KeystrokeEvent) -> bool {
    event.keystroke.key == "escape" && !event.keystroke.modifiers.modified()
}

pub fn observe<T: 'static>(
    owner: impl Fn(&T, &Window, &App) -> Option<Entity<Composer>> + 'static,
    window: &mut Window,
    cx: &mut Context<T>,
) -> [Subscription; 2] {
    let keys = cx.observe_keystrokes(move |this, event, window, cx| {
        if event.keystroke.key != "escape" || event.action.is_some() {
            disarm(cx);
            return;
        }
        if !plain_escape(event) {
            return;
        }
        if let Some(composer) = owner(this, window, cx) {
            composer.update(cx, |composer, cx| composer.escape(cx));
        }
    });
    let leave = cx.observe_window_activation(window, |_, window, cx| {
        if !window.is_window_active() {
            disarm(cx);
        }
    });
    [keys, leave]
}

pub fn pointer_disarms() -> impl IntoElement {
    canvas(
        |_, _, _| {},
        |_, _, window, _| {
            window.on_mouse_event(|_: &MouseDownEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    disarm(cx);
                }
            });
        },
    )
    .absolute()
    .size_0()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_tabs_the_front_tab_owns_escape_whatever_holds_focus() {
        let expanded = ["a", "b"];
        assert_eq!(
            escape_owner(true, Some(&"b"), &expanded, Some(&"a")),
            EscapeOwner::Side("b")
        );
        assert_eq!(
            escape_owner(true, None, &expanded, Some(&"a")),
            EscapeOwner::Main
        );
    }

    #[test]
    fn with_columns_the_focused_visible_column_owns_escape_and_otherwise_the_main_chat() {
        let expanded = ["b", "c"];
        assert_eq!(
            escape_owner(false, None, &expanded, Some(&"c")),
            EscapeOwner::Side("c")
        );
        assert_eq!(
            escape_owner(false, None, &expanded, Some(&"a")),
            EscapeOwner::Main,
            "a folded column is not on screen to own Escape"
        );
        assert_eq!(
            escape_owner(false, None, &expanded, None),
            EscapeOwner::Main
        );
    }
}
