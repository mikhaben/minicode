use std::time::{Duration, Instant};

use gpui::{
    App, FocusHandle, Hsla, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    ParentElement, SharedString, Styled, Window, anchored, deferred, div, point, prelude::*, px,
};

use crate::backdrop::{Backdrop, backdrop};
use crate::motion::{CubicBezier, Still, still};

pub const ENTER: Duration = Duration::from_millis(200);
pub const REDUCED_FADE: Duration = Duration::from_millis(150);
pub const RISE: f32 = 8.;
pub const LIFT: Duration = Duration::from_millis(200);
pub const LIFT_EASE: CubicBezier = CubicBezier::new(0.16, 1., 0.3, 1.);
pub const BACKDROP_IN: Duration = Duration::from_millis(160);
pub const BACKDROP_EASE: CubicBezier = CubicBezier::new(0., 0., 0.58, 1.);
const MODAL_PRIORITY: usize = 30;

#[derive(Clone)]
pub struct ModalFocus(FocusHandle);

impl ModalFocus {
    pub fn new(cx: &mut App) -> Self {
        Self(cx.focus_handle())
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.0, cx);
    }

    pub fn contains_focused(&self, window: &Window, cx: &App) -> bool {
        self.0.contains_focused(window, cx)
    }

    pub fn enter_after_frame(&self, window: &Window, cx: &mut App) {
        let handle = self.0.clone();
        window.defer(cx, move |window, cx| {
            if !handle.contains_focused(window, cx) {
                window.focus(&handle, cx);
            }
        });
    }

    pub(crate) fn handle(&self) -> &FocusHandle {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Entering,
    Leaving,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    None,
    Fade,
    Lift,
}

#[derive(Clone, Debug)]
pub struct Modal {
    pub id: SharedString,
    pub scrim: Hsla,
    pub ease: [f32; 4],
    pub motion: Motion,
    pub blur: Option<Backdrop>,
    pub phase: Phase,
    pub opening: u64,
}

struct Epoch {
    phase: Phase,
    since: Instant,
}

pub fn transition(motion: Motion, cx: &App) -> Duration {
    match (motion, still(cx)) {
        (Motion::None, _) | (_, Some(Still::Capture)) | (Motion::Lift, Some(Still::Reduced)) => {
            Duration::ZERO
        }
        (Motion::Fade, Some(Still::Reduced)) => REDUCED_FADE,
        (Motion::Fade, None) => ENTER,
        (Motion::Lift, None) => LIFT,
    }
}

pub fn modal(
    window: &mut Window,
    cx: &mut App,
    modal: Modal,
    focus: &ModalFocus,
    content: impl IntoElement,
    on_dismiss: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    modal_with_keys(window, cx, modal, focus, content, on_dismiss, |_, _, _| {
        false
    })
}

pub fn modal_with_keys(
    window: &mut Window,
    cx: &mut App,
    modal: Modal,
    focus: &ModalFocus,
    content: impl IntoElement,
    on_dismiss: impl Fn(&mut Window, &mut App) + Clone + 'static,
    on_key: impl Fn(&KeyDownEvent, &mut Window, &mut App) -> bool + 'static,
) -> impl IntoElement {
    let viewport = window.viewport_size();
    let duration = transition(modal.motion, cx);
    let now = cx.background_executor().now();
    let epoch = window.use_keyed_state(
        SharedString::from(format!(
            "modal-epoch-{}-{}-{:?}",
            modal.id,
            modal.opening,
            focus.handle()
        )),
        cx,
        |_, _| Epoch {
            phase: modal.phase,
            since: now,
        },
    );
    let elapsed = epoch.update(cx, |epoch, _| {
        if epoch.phase != modal.phase {
            epoch.phase = modal.phase;
            epoch.since = now;
        }
        now.saturating_duration_since(epoch.since)
    });
    let progress = if duration.is_zero() {
        1.
    } else {
        (elapsed.as_secs_f32() / duration.as_secs_f32()).min(1.)
    };
    if progress < 1. {
        window.request_animation_frame();
    }
    let (curve, veil, direction) = match modal.motion {
        Motion::Lift => (
            LIFT_EASE,
            BACKDROP_EASE.at(if duration.is_zero() {
                1.
            } else {
                elapsed.as_secs_f32() / BACKDROP_IN.as_secs_f32()
            }),
            -1.,
        ),
        _ => {
            let ease = CubicBezier::new(modal.ease[0], modal.ease[1], modal.ease[2], modal.ease[3]);
            (ease, ease.at(progress), 1.)
        }
    };
    let eased = curve.at(progress);
    let (shown, veil) = match modal.phase {
        Phase::Entering => (eased, veil),
        Phase::Leaving => (1. - eased, 1. - veil),
    };
    let rise = match still(cx) {
        None => direction * RISE * (1. - shown),
        Some(_) => 0.,
    };
    let mut scrim = modal.scrim;
    scrim.a *= veil;
    let dismiss_key = on_dismiss.clone();
    let selector = format!("{}-modal", modal.id);
    let root =
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .track_focus(focus.handle())
            .relative()
            .children(crate::locator::surface(cx, "dialog", modal.id.clone()))
            .w(viewport.width)
            .h(viewport.height)
            .occlude()
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    dismiss_key(window, cx);
                } else if on_key(event, window, cx) {
                    cx.stop_propagation();
                }
            })
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                on_dismiss(window, cx)
            })
            .child(div().absolute().inset_0().map(
                |cover| match modal.blur.filter(|_| scrim.a > 0.) {
                    Some(blur) => cover.child(backdrop(
                        Backdrop {
                            blur: blur.blur * veil,
                            ..blur
                        },
                        scrim,
                        px(0.),
                    )),
                    None => cover.bg(scrim),
                },
            ))
            .child(
                div().absolute().inset_0().child(
                    div()
                        .relative()
                        .top(px(-rise))
                        .size_full()
                        .opacity(shown)
                        .child(content),
                ),
            );
    deferred(anchored().position(point(px(0.), px(0.))).child(root)).with_priority(MODAL_PRIORITY)
}
