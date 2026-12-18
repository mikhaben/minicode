use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, BoxShadow, DispatchPhase, Display, Element, ElementId, FocusHandle,
    Global, GlobalElementId, Hsla, InspectorElementId, InteractiveElement, IntoElement,
    KeyDownEvent, LayoutId, MouseDownEvent, ParentElement, Pixels, Point, Position, RenderOnce,
    Size, Style, Styled, Window, canvas, deferred, div, point, prelude::FluentBuilder, px, size,
};
use minicode_theme::{RADIUS_DESKTOP, SHADOW_PANEL};

use crate::backdrop::{Backdrop, backdrop};
use crate::motion::CubicBezier;
use crate::redraw::redraw_next_frame;
use crate::screenshot;
use crate::theme::theme;

pub const DEFAULT_GAP: Pixels = px(6.);
pub const DEFAULT_VIEWPORT_MARGIN: Pixels = px(8.);
pub const FROST_OPACITY_DEFAULT: f32 = 0.85;
const FRAME_BORDER: Pixels = px(1.);
const ENTRANCE: Duration = Duration::from_millis(170);
const ENTRANCE_EASE: CubicBezier = CubicBezier::new(0.16, 1., 0.3, 1.);
const ENTRANCE_TRAVEL: Pixels = px(8.);
const LAYER_PRIORITY: usize = 40;
const INLINE_MAX_HEIGHT: Pixels = px(400.);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Top,
    Bottom,
    Left,
    Right,
}

impl Side {
    fn opposite(self) -> Side {
        match self {
            Side::Top => Side::Bottom,
            Side::Bottom => Side::Top,
            Side::Left => Side::Right,
            Side::Right => Side::Left,
        }
    }

    fn is_vertical(self) -> bool {
        matches!(self, Side::Top | Side::Bottom)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Start,
    Center,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PopoverOptions {
    pub side: Side,
    pub align: Align,
    pub gap: Pixels,
    pub viewport_margin: Pixels,
    pub width: Option<Pixels>,
    pub min_height: Option<Pixels>,
    pub max_height: Option<Pixels>,
}

impl Default for PopoverOptions {
    fn default() -> Self {
        Self {
            side: Side::Bottom,
            align: Align::Start,
            gap: DEFAULT_GAP,
            viewport_margin: DEFAULT_VIEWPORT_MARGIN,
            width: None,
            min_height: None,
            max_height: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Edge {
    Top(Pixels),
    Bottom(Pixels),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub side: Side,
    pub left: Pixels,
    pub edge: Edge,
    pub width: Pixels,
    pub max_height: Pixels,
}

impl Placement {
    pub fn top(&self, height: Pixels, viewport: Size<Pixels>) -> Pixels {
        match self.edge {
            Edge::Top(top) => top,
            Edge::Bottom(bottom) => viewport.height - bottom - height.min(self.max_height),
        }
    }
}

fn clamp(value: Pixels, min: Pixels, max: Pixels) -> Pixels {
    value.max(min).min(min.max(max))
}

fn room_on(
    side: Side,
    anchor: Bounds<Pixels>,
    viewport: Size<Pixels>,
    gap: Pixels,
    viewport_margin: Pixels,
) -> Pixels {
    match side {
        Side::Top => anchor.top() - gap - viewport_margin,
        Side::Bottom => viewport.height - anchor.bottom() - gap - viewport_margin,
        Side::Left => anchor.left() - gap - viewport_margin,
        Side::Right => viewport.width - anchor.right() - gap - viewport_margin,
    }
}

fn cross_start(align: Align, start: Pixels, end: Pixels, length: Pixels) -> Pixels {
    match align {
        Align::Start => start,
        Align::End => end - length,
        Align::Center => start + (end - start) / 2. - length / 2.,
    }
}

pub fn place(
    anchor: Bounds<Pixels>,
    popover: Size<Pixels>,
    viewport: Size<Pixels>,
    options: PopoverOptions,
) -> Placement {
    let PopoverOptions {
        side: preferred,
        align,
        gap,
        viewport_margin,
        ..
    } = options;
    let width = options
        .width
        .unwrap_or(popover.width)
        .min((viewport.width - viewport_margin * 2.).max(px(0.)));
    let wanted = popover
        .height
        .max(options.min_height.unwrap_or(px(0.)))
        .min(options.max_height.unwrap_or(Pixels::MAX));
    let needed = if preferred.is_vertical() {
        wanted
    } else {
        width
    };
    let room = room_on(preferred, anchor, viewport, gap, viewport_margin);
    let flipped = room_on(preferred.opposite(), anchor, viewport, gap, viewport_margin);
    let side = if room >= needed || flipped <= room {
        preferred
    } else {
        preferred.opposite()
    };

    if side.is_vertical() {
        let left = clamp(
            cross_start(align, anchor.left(), anchor.right(), width),
            viewport_margin,
            viewport.width - width - viewport_margin,
        );
        let available = room_on(side, anchor, viewport, gap, viewport_margin)
            .max(options.min_height.unwrap_or(px(0.)));
        let max_height = available.min(options.max_height.unwrap_or(Pixels::MAX));
        let edge = if side == Side::Bottom {
            Edge::Top(anchor.bottom() + gap)
        } else {
            Edge::Bottom(viewport.height - anchor.top() + gap)
        };
        return Placement {
            side,
            left,
            edge,
            width,
            max_height,
        };
    }

    let capped = options
        .max_height
        .unwrap_or(Pixels::MAX)
        .min((viewport.height - viewport_margin * 2.).max(px(0.)));
    let height = popover.height.min(capped);
    let top = clamp(
        cross_start(align, anchor.top(), anchor.bottom(), height),
        viewport_margin,
        viewport.height - height - viewport_margin,
    );
    let raw_left = if side == Side::Right {
        anchor.right() + gap
    } else {
        anchor.left() - gap - width
    };
    Placement {
        side,
        left: clamp(
            raw_left,
            viewport_margin,
            viewport.width - width - viewport_margin,
        ),
        edge: Edge::Top(top),
        width,
        max_height: capped.min(viewport.height - top - viewport_margin),
    }
}

#[derive(Clone, Default)]
pub struct AnchorSlot(Rc<Cell<Option<Bounds<Pixels>>>>);

impl AnchorSlot {
    pub fn bounds(&self) -> Option<Bounds<Pixels>> {
        self.0.get()
    }

    pub fn probe(&self) -> impl IntoElement + use<> {
        let slot = self.clone();
        canvas(
            move |bounds, _, _| slot.0.set(Some(bounds)),
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }
}

#[derive(Clone)]
pub enum Anchor {
    Slot(AnchorSlot),
    Point(Point<Pixels>),
    Submenu {
        row: AnchorSlot,
        surface: AnchorSlot,
    },
}

impl Anchor {
    fn bounds(&self) -> Option<Bounds<Pixels>> {
        match self {
            Anchor::Slot(slot) => slot.bounds(),
            Anchor::Point(point) => Some(Bounds::new(*point, size(px(0.), px(0.)))),
            Anchor::Submenu { row, surface } => {
                let row = row.bounds()?;
                let surface = surface.bounds().unwrap_or(row);
                Some(Bounds::new(
                    point(surface.left(), row.top()),
                    size(surface.size.width, row.size.height),
                ))
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dismiss {
    Outside,
    Escape,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PopoverSurface {
    pub fill: Hsla,
    pub radius: Pixels,
    pub shadow: Vec<BoxShadow>,
}

pub struct FrostOpacity(pub f32);

impl Global for FrostOpacity {}

type DismissHandler = Rc<dyn Fn(Dismiss, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Popover {
    id: ElementId,
    anchor: Anchor,
    options: PopoverOptions,
    constrain_height: bool,
    on_dismiss: Option<DismissHandler>,
    dismiss_on_escape: bool,
    autofocus: bool,
    surface: Option<PopoverSurface>,
    inline: bool,
    priority: usize,
    track: Vec<AnchorSlot>,
    ignore: Vec<AnchorSlot>,
    children: Vec<AnyElement>,
}

impl Popover {
    pub fn new(id: impl Into<ElementId>, anchor: Anchor) -> Self {
        Self {
            id: id.into(),
            anchor,
            options: PopoverOptions::default(),
            constrain_height: true,
            on_dismiss: None,
            dismiss_on_escape: true,
            autofocus: false,
            surface: None,
            inline: false,
            priority: LAYER_PRIORITY,
            track: Vec::new(),
            ignore: Vec::new(),
            children: Vec::new(),
        }
    }

    pub fn inline(mut self, inline: bool) -> Self {
        self.inline = inline;
        self
    }

    pub fn priority(mut self, priority: usize) -> Self {
        self.priority = priority;
        self
    }

    pub fn track(mut self, slot: AnchorSlot) -> Self {
        self.track.push(slot);
        self
    }

    pub fn ignore(mut self, slot: AnchorSlot) -> Self {
        self.ignore.push(slot);
        self
    }

    pub fn options(mut self, options: PopoverOptions) -> Self {
        self.options = options;
        self
    }

    pub fn unconstrained_height(mut self) -> Self {
        self.constrain_height = false;
        self
    }

    pub fn autofocus(mut self) -> Self {
        self.autofocus = true;
        self
    }

    pub fn surface(mut self, surface: Option<PopoverSurface>) -> Self {
        self.surface = surface;
        self
    }

    pub fn keep_on_escape(mut self) -> Self {
        self.dismiss_on_escape = false;
        self
    }

    pub fn on_dismiss(
        mut self,
        handler: impl Fn(Dismiss, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_dismiss = Some(Rc::new(handler));
        self
    }
}

impl ParentElement for Popover {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

pub fn frost_tint(cx: &App) -> gpui::Hsla {
    let opacity = cx
        .try_global::<FrostOpacity>()
        .map_or(FROST_OPACITY_DEFAULT, |frost| frost.0);
    theme(cx).bg.opacity(opacity)
}

pub fn frost(radius: Pixels, cx: &App) -> impl IntoElement + use<> {
    backdrop(Backdrop::MINICODE_FROST, frost_tint(cx), radius)
}

pub fn frost_border(radius: Pixels, cx: &App) -> impl IntoElement + use<> {
    div()
        .absolute()
        .inset_0()
        .rounded(radius)
        .border(FRAME_BORDER)
        .border_color(theme(cx).stroke_control)
}

fn entrance(opened: Instant, cx: &App) -> f32 {
    if cx.reduce_motion() || screenshot::capturing(cx) {
        return 1.;
    }
    let elapsed = opened.elapsed().as_secs_f32() / ENTRANCE.as_secs_f32();
    ENTRANCE_EASE.at(elapsed)
}

fn entrance_offset(side: Side, progress: f32) -> Point<Pixels> {
    let remaining = ENTRANCE_TRAVEL * (1. - progress);
    match side {
        Side::Top => point(px(0.), remaining),
        Side::Bottom => point(px(0.), -remaining),
        Side::Left => point(remaining, px(0.)),
        Side::Right => point(-remaining, px(0.)),
    }
}

impl RenderOnce for Popover {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let opened = window.use_keyed_state(self.id.clone(), cx, |_, cx| Opened {
            at: Instant::now(),
            max_height: Rc::new(Cell::new(None)),
            focus: cx.focus_handle(),
            focused: Rc::new(Cell::new(false)),
        });
        let Opened {
            at,
            max_height: placed_max,
            focus,
            focused,
        } = opened.read(cx).clone();
        if self.autofocus && !focused.replace(true) {
            window.focus(&focus, cx);
        }
        let escape = self.on_dismiss.clone().filter(|_| self.dismiss_on_escape);
        if self.inline {
            return div()
                .id(self.id)
                .track_focus(&focus)
                .when_some(escape, |frame, dismiss| {
                    frame.on_key_down(move |event: &KeyDownEvent, window, cx| {
                        if event.keystroke.key == "escape" {
                            cx.stop_propagation();
                            dismiss(Dismiss::Escape, window, cx);
                        }
                    })
                })
                .relative()
                .flex()
                .flex_col()
                .w_full()
                .max_h(self.options.max_height.unwrap_or(INLINE_MAX_HEIGHT))
                .overflow_hidden()
                .children(self.children)
                .into_any_element();
        }
        let progress = entrance(at, cx);
        if progress < 1. {
            window.request_animation_frame();
        }
        let radius = self
            .surface
            .as_ref()
            .map_or(RADIUS_DESKTOP.lg, |surface| surface.radius);
        let viewport = window.viewport_size();
        let max_height = placed_max.get().unwrap_or_else(|| {
            self.options
                .max_height
                .unwrap_or(Pixels::MAX)
                .min(viewport.height - self.options.viewport_margin * 2.)
        });
        let frame = div()
            .id(self.id.clone())
            .children(crate::locator::surface(cx, self.id.to_string(), "Popup"))
            .track_focus(&focus)
            .when_some(escape, |frame, dismiss| {
                frame.on_key_down(move |event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        dismiss(Dismiss::Escape, window, cx);
                    }
                })
            })
            .occlude()
            .relative()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(radius)
            .opacity(progress)
            .when_some(self.options.width, |frame, width| frame.w(width))
            .when(self.constrain_height, |frame| frame.max_h(max_height));
        let surface = self.surface;
        let frame = match surface.clone() {
            Some(surface) => frame.shadow(surface.shadow).bg(surface.fill),
            None => frame.shadow(vec![SHADOW_PANEL]).child(frost(radius, cx)),
        };
        let frame = frame
            .children(self.track.iter().map(AnchorSlot::probe))
            .child(
                div()
                    .relative()
                    .m(FRAME_BORDER)
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .children(self.children),
            )
            .when(surface.is_none(), |frame| {
                frame.child(frost_border(radius, cx))
            });
        div()
            .absolute()
            .child(
                deferred(Placed {
                    placed_max: self.constrain_height.then_some(placed_max),
                    anchor: self.anchor,
                    options: self.options,
                    progress,
                    frame: frame.into_any_element(),
                    on_dismiss: self.on_dismiss,
                    ignore: self.ignore,
                })
                .with_priority(self.priority),
            )
            .into_any_element()
    }
}

#[derive(Clone)]
struct Opened {
    at: Instant,
    max_height: Rc<Cell<Option<Pixels>>>,
    focus: FocusHandle,
    focused: Rc<Cell<bool>>,
}

struct Placed {
    placed_max: Option<Rc<Cell<Option<Pixels>>>>,
    anchor: Anchor,
    options: PopoverOptions,
    progress: f32,
    frame: AnyElement,
    on_dismiss: Option<DismissHandler>,
    ignore: Vec<AnchorSlot>,
}

impl IntoElement for Placed {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Placed {
    type RequestLayoutState = LayoutId;
    type PrepaintState = Option<Bounds<Pixels>>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, LayoutId) {
        let child = self.frame.request_layout(window, cx);
        let style = Style {
            position: Position::Absolute,
            display: Display::Flex,
            ..Style::default()
        };
        (window.request_layout(style, [child], cx), child)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        child: &mut LayoutId,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Bounds<Pixels>> {
        let anchor = self.anchor.bounds()?;
        let surface = window.layout_bounds(*child).size;
        let viewport = window.viewport_size();
        let placement = place(anchor, surface, viewport, self.options);
        if let Some(placed_max) = &self.placed_max
            && placed_max.get() != Some(placement.max_height)
        {
            placed_max.set(Some(placement.max_height));
            redraw_next_frame(window);
        }
        let target = point(
            placement.left.round(),
            placement.top(surface.height, viewport).round(),
        );
        let moving = target + entrance_offset(placement.side, self.progress);
        window.with_element_offset(moving - bounds.origin, |window| {
            self.frame.prepaint(window, cx)
        });
        Some(Bounds::new(moving, surface))
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut LayoutId,
        surface: &mut Option<Bounds<Pixels>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(surface) = *surface else {
            return;
        };
        self.frame.paint(window, cx);
        let Some(dismiss) = self.on_dismiss.clone() else {
            return;
        };
        let anchor = self.anchor.bounds();
        let ignore = self.ignore.clone();
        let outside = move |position: &Point<Pixels>| {
            !surface.contains(position)
                && !anchor.is_some_and(|anchor| anchor.contains(position))
                && !ignore.iter().any(|region| {
                    region
                        .bounds()
                        .is_some_and(|bounds| bounds.contains(position))
                })
        };
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Capture && outside(&event.position) {
                dismiss(Dismiss::Outside, window, cx);
            }
        });
    }
}
