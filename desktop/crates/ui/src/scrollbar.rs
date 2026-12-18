use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    Along, App, Axis, Bounds, Corners, DispatchPhase, EntityId, Hsla, IntoElement, ListState,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, ScrollHandle, Styled,
    Window, canvas, fill, point, px, size,
};

use minicode_theme::RADIUS_DESKTOP;

use crate::theme::theme;

pub const SCROLLBAR_WIDTH: Pixels = px(6.);
pub const ACTIVE_THUMB_WIDTH: Pixels = px(8.);
pub const TRACK_WIDTH: Pixels = px(12.);
pub const MIN_THUMB: Pixels = px(48.);
pub const SHOWN_FOR: Duration = Duration::from_secs(2);
pub const GONE_AFTER: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollbarColors {
    pub idle: Hsla,
    pub active: Hsla,
}

impl ScrollbarColors {
    pub fn minicode(theme: &minicode_theme::Theme) -> Self {
        Self {
            idle: theme.fill_strong,
            active: theme.text_faint,
        }
    }

    pub fn minibot(tokens: &minicode_theme::MiniTokens) -> Self {
        Self {
            idle: tokens.line2,
            active: tokens.ink3,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gutter {
    pub width: Pixels,
    pub thumb: Pixels,
    pub color: Hsla,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thumb {
    pub top: Pixels,
    pub height: Pixels,
}

pub fn thumb(viewport: Pixels, max_offset: Pixels, scrolled: Pixels) -> Option<Thumb> {
    if viewport <= Pixels::ZERO || max_offset <= Pixels::ZERO {
        return None;
    }
    let content = viewport + max_offset;
    let height = (viewport * (viewport / content))
        .max(MIN_THUMB.min(viewport / 2.))
        .min(viewport);
    let travel = viewport - height;
    let share = (scrolled / max_offset).clamp(0., 1.);
    Some(Thumb {
        top: travel * share,
        height,
    })
}

pub fn offset_for_thumb_top(top: Pixels, viewport: Pixels, max_offset: Pixels) -> Pixels {
    let Some(Thumb { height, .. }) = thumb(viewport, max_offset, Pixels::ZERO) else {
        return Pixels::ZERO;
    };
    let travel = viewport - height;
    if travel <= Pixels::ZERO {
        return Pixels::ZERO;
    }
    max_offset * (top / travel).clamp(0., 1.)
}

pub fn shown_alpha(since_scroll: Duration) -> f32 {
    if since_scroll <= SHOWN_FOR {
        return 1.;
    }
    let fading = (since_scroll - SHOWN_FOR).as_secs_f32() / (GONE_AFTER - SHOWN_FOR).as_secs_f32();
    (1. - fading).clamp(0., 1.)
}

pub(crate) type ScrollCallback = Rc<dyn Fn(&mut App)>;

#[derive(Default)]
struct Overlay {
    grab: Cell<Option<Pixels>>,
    seen_offset: Cell<Option<Pixels>>,
    scrolled_at: Cell<Option<Instant>>,
    hovered: Cell<bool>,
    wake_pending: Cell<bool>,
    on_scroll: RefCell<Option<ScrollCallback>>,
}

#[derive(Clone, Default)]
pub struct ScrollbarState(Rc<Overlay>);

impl ScrollbarState {
    pub fn is_dragging(&self) -> bool {
        self.0.grab.get().is_some()
    }

    pub(crate) fn set_on_scroll(&self, handler: ScrollCallback) {
        *self.0.on_scroll.borrow_mut() = Some(handler);
    }

    fn notify_scrolled(&self, cx: &mut App) {
        let Some(handler) = self.0.on_scroll.borrow().clone() else {
            return;
        };
        cx.defer(move |cx| handler(cx));
    }

    fn alpha(&self, now: Instant) -> f32 {
        if self.is_dragging() || self.0.hovered.get() {
            return 1.;
        }
        self.0
            .scrolled_at
            .get()
            .map_or(0., |at| shown_alpha(now.saturating_duration_since(at)))
    }

    fn note_offset(&self, scrolled: Pixels, now: Instant) {
        let seen = self.0.seen_offset.replace(Some(scrolled));
        if seen.is_some_and(|seen| seen != scrolled) {
            self.0.scrolled_at.set(Some(now));
        }
    }

    fn wake_when_fading(&self, now: Instant, owner: EntityId, window: &mut Window, cx: &mut App) {
        let Some(at) = self.0.scrolled_at.get() else {
            return;
        };
        let since = now.saturating_duration_since(at);
        if since > GONE_AFTER || self.is_dragging() || self.0.hovered.get() {
            return;
        }
        if since >= SHOWN_FOR {
            window.on_next_frame(move |_, cx| cx.notify(owner));
            return;
        }
        if self.0.wake_pending.replace(true) {
            return;
        }
        let state = self.clone();
        let timer = cx.background_executor().timer(SHOWN_FOR - since);
        window
            .spawn(cx, async move |cx| {
                timer.await;
                state.0.wake_pending.set(false);
                cx.update(|_, cx| cx.notify(owner)).ok();
            })
            .detach();
    }
}

#[derive(Clone)]
enum Source {
    List(ListState),
    Handle(ScrollHandle, Axis),
}

impl Source {
    fn axis(&self) -> Axis {
        match self {
            Self::List(_) => Axis::Vertical,
            Self::Handle(_, axis) => *axis,
        }
    }
    fn max_offset_for_scrollbar(&self) -> gpui::Point<Pixels> {
        match self {
            Self::List(state) => state.max_offset_for_scrollbar(),
            Self::Handle(state, _) => state.max_offset(),
        }
    }
    fn scroll_px_offset_for_scrollbar(&self) -> gpui::Point<Pixels> {
        match self {
            Self::List(state) => state.scroll_px_offset_for_scrollbar(),
            Self::Handle(state, _) => state.offset(),
        }
    }
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        match self {
            Self::List(state) => state.viewport_bounds(),
            Self::Handle(state, _) => state.bounds(),
        }
    }
    fn scrollbar_drag_started(&self) {
        if let Self::List(state) = self {
            state.scrollbar_drag_started();
        }
    }
    fn scrollbar_drag_ended(&self) {
        if let Self::List(state) = self {
            state.scrollbar_drag_ended();
        }
    }
    fn set_offset_from_scrollbar(&self, offset: Pixels) {
        match self {
            Self::List(state) => state.set_offset_from_scrollbar(point(Pixels::ZERO, offset)),
            Self::Handle(state, axis) => {
                let max = state.max_offset().along(*axis);
                state.set_offset(
                    state
                        .offset()
                        .apply_along(*axis, |_| offset.clamp(-max, Pixels::ZERO)),
                )
            }
        }
    }
    fn scroll_by(&self, delta: Pixels) {
        match self {
            Self::List(state) => state.scroll_by(delta),
            Self::Handle(state, axis) => {
                self.set_offset_from_scrollbar(state.offset().along(*axis) - delta)
            }
        }
    }
}

fn scrolled(state: &Source) -> Pixels {
    -state.scroll_px_offset_for_scrollbar().along(state.axis())
}

pub fn thumb_bounds(track: Bounds<Pixels>, thumb: Thumb, width: Pixels) -> Bounds<Pixels> {
    thumb_bounds_along(track, thumb, width, Axis::Vertical)
}

fn thumb_bounds_along(
    track: Bounds<Pixels>,
    thumb: Thumb,
    width: Pixels,
    axis: Axis,
) -> Bounds<Pixels> {
    let across = axis.invert();
    let width = width.min(track.size.along(across));
    let inset = (track.size.along(across) - width) / 2.;
    match axis {
        Axis::Vertical => Bounds::new(
            point(track.origin.x + inset, track.origin.y + thumb.top),
            size(width, thumb.height),
        ),
        Axis::Horizontal => Bounds::new(
            point(track.origin.x + thumb.top, track.origin.y + inset),
            size(thumb.height, width),
        ),
    }
}

fn paint_thumb(bounds: Bounds<Pixels>, color: Hsla, radius: Pixels, window: &mut Window) {
    let corners = Corners::all(radius).clamp_radii_for_quad_size(bounds.size);
    window.paint_quad(fill(bounds, color).corner_radii(corners));
}

#[derive(Clone, Copy)]
struct Look {
    track: Pixels,
    thumb: Pixels,
    active_thumb: Pixels,
}

const OVERLAY: Look = Look {
    track: TRACK_WIDTH,
    thumb: SCROLLBAR_WIDTH,
    active_thumb: ACTIVE_THUMB_WIDTH,
};

pub fn scrollbar(state: &ListState, scrollbar: &ScrollbarState) -> impl IntoElement + use<> {
    bar(
        Source::List(state.clone()),
        scrollbar,
        OVERLAY,
        |active, cx: &App| {
            let tokens = theme(cx);
            if active {
                tokens.text_faint
            } else {
                tokens.fill_strong
            }
        },
    )
}

pub fn scrollbar_in(
    state: &ListState,
    scrollbar: &ScrollbarState,
    gutter: Gutter,
) -> impl IntoElement + use<> {
    bar(
        Source::List(state.clone()),
        scrollbar,
        Look {
            track: gutter.width,
            thumb: gutter.thumb,
            active_thumb: gutter.thumb,
        },
        move |_, _: &App| gutter.color,
    )
}

pub fn scroll_handle_bar(
    state: &ScrollHandle,
    scrollbar: &ScrollbarState,
    colors: ScrollbarColors,
) -> impl IntoElement + use<> {
    bar(
        Source::Handle(state.clone(), Axis::Vertical),
        scrollbar,
        OVERLAY,
        move |active, _| {
            if active { colors.active } else { colors.idle }
        },
    )
}

pub fn horizontal_scroll_handle_bar(
    state: &ScrollHandle,
    scrollbar: &ScrollbarState,
    colors: ScrollbarColors,
) -> impl IntoElement + use<> {
    bar(
        Source::Handle(state.clone(), Axis::Horizontal),
        scrollbar,
        OVERLAY,
        move |active, _| {
            if active { colors.active } else { colors.idle }
        },
    )
}

fn bar<C: Fn(bool, &App) -> Hsla + 'static>(
    state: Source,
    overlay: &ScrollbarState,
    look: Look,
    color: C,
) -> impl IntoElement + use<C> {
    let overlay = overlay.clone();
    let axis = state.axis();
    let placed = canvas(
        |_, _, _| {},
        move |track, (), window, cx| {
            let now = cx.background_executor().now();
            let owner = window.current_view();
            let viewport = state.viewport_bounds().size.along(axis);
            let max_offset = state.max_offset_for_scrollbar().along(axis);
            let Some(shown) = thumb(viewport, max_offset, scrolled(&state)) else {
                overlay.0.hovered.set(false);
                return;
            };
            overlay.note_offset(scrolled(&state), now);
            let hovered = track.contains(&window.mouse_position());
            overlay.0.hovered.set(hovered);
            let alpha = overlay.alpha(now);
            let hover_state = overlay.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble
                    && track.contains(&event.position) != hover_state.0.hovered.get()
                {
                    cx.notify(owner);
                }
            });
            if alpha <= 0. {
                return;
            }
            overlay.wake_when_fading(now, owner, window, cx);
            let active = hovered || overlay.is_dragging();
            let at = thumb_bounds_along(
                track,
                shown,
                if active {
                    look.active_thumb
                } else {
                    look.thumb
                },
                axis,
            );
            let thumb_hovered = at.contains(&window.mouse_position());
            let ink = color(thumb_hovered || overlay.is_dragging(), cx);
            paint_thumb(at, ink.opacity(alpha), RADIUS_DESKTOP.pill, window);

            let (down_state, down_overlay) = (state.clone(), overlay.clone());
            window.on_mouse_event(move |event: &MouseDownEvent, phase, _, cx| {
                if phase != DispatchPhase::Bubble
                    || event.button != MouseButton::Left
                    || !track.contains(&event.position)
                {
                    return;
                }
                cx.stop_propagation();
                if at.contains(&event.position) {
                    down_overlay
                        .0
                        .grab
                        .set(Some(event.position.along(axis) - at.origin.along(axis)));
                    down_state.scrollbar_drag_started();
                    down_overlay.notify_scrolled(cx);
                } else if event.position.along(axis) < at.origin.along(axis) {
                    down_state.scroll_by(-viewport);
                    down_overlay.notify_scrolled(cx);
                } else {
                    down_state.scroll_by(viewport);
                    down_overlay.notify_scrolled(cx);
                }
                cx.notify(owner);
            });
            let (move_state, move_overlay) = (state.clone(), overlay.clone());
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                if let Some(grab) = move_overlay.0.grab.get() {
                    let top = event.position.along(axis) - track.origin.along(axis) - grab;
                    let offset = offset_for_thumb_top(top, viewport, max_offset);
                    move_state.set_offset_from_scrollbar(-offset);
                    move_overlay.notify_scrolled(cx);
                    cx.notify(owner);
                } else if at.contains(&event.position) != thumb_hovered {
                    cx.notify(owner);
                }
            });
            let (up_state, up_overlay) = (state.clone(), overlay.clone());
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble
                    && event.button == MouseButton::Left
                    && up_overlay.0.grab.take().is_some()
                {
                    up_overlay
                        .0
                        .scrolled_at
                        .set(Some(cx.background_executor().now()));
                    up_state.scrollbar_drag_ended();
                    up_overlay.notify_scrolled(cx);
                    cx.notify(owner);
                }
            });
        },
    )
    .absolute()
    .bottom_0()
    .right_0();
    match axis {
        Axis::Vertical => placed.top_0().w(look.track),
        Axis::Horizontal => placed.left_0().h(look.track),
    }
}
