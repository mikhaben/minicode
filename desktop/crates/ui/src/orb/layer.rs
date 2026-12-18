use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext, AvailableSpace, Bounds, ContentMask, Element, ElementId, Entity,
    GlobalElementId, InspectorElementId, IntoElement, LayoutId, Pixels, Style, Window, size,
};

use super::{
    Inks, OrbPalette, OrbTrack, Request, lease_rate, orb_palette, paint, reduced_hold, seconds,
    square,
};
use crate::motion::{Rate, lease_for, still};
use crate::screenshot::capturing;
use crate::sweep::{ShimmerPaint, shimmer_band};
use crate::theme;

thread_local! {
    static OPEN: RefCell<Vec<Host>> = const { RefCell::new(Vec::new()) };
}

type Host = Rc<RefCell<Layer>>;

#[derive(Default)]
pub struct Layer {
    prepainting: bool,
    begun: bool,
    slots: Vec<Slot>,
    shimmers: Vec<(ShimmerPaint, f32)>,
    occluders: Vec<Bounds<Pixels>>,
    tracks: HashMap<GlobalElementId, HostedTrack>,
    ticker: Option<Entity<Ticker>>,
}

struct Ticker;

#[derive(Default)]
struct HostedTrack {
    track: OrbTrack,
    shown: bool,
}

impl Layer {
    fn show_track(&mut self, id: Option<&GlobalElementId>) -> OrbTrack {
        let id = id.expect("a hosted orb has an id").clone();
        let hosted = self.tracks.entry(id).or_default();
        hosted.shown = true;
        hosted.track.clone()
    }
}

struct Slot {
    track: OrbTrack,
    request: Request,
    palette: Option<OrbPalette>,
    tinted: bool,
    bounds: Bounds<Pixels>,
    mask: ContentMask<Pixels>,
    opacity: f32,
    phase: f64,
    occluder_from: usize,
}

struct Opened;

pub(crate) struct ShimmerSlot {
    host: Host,
    index: usize,
}

impl ShimmerSlot {
    pub(crate) fn opacity(&self, opacity: f32) {
        self.host.borrow_mut().shimmers[self.index].1 = opacity;
    }
}

pub(crate) fn place_shimmer(frame: ShimmerPaint) -> Result<ShimmerSlot, ShimmerPaint> {
    let Some(host) = open_host() else {
        return Err(frame);
    };
    let mut layer = host.borrow_mut();
    if !layer.prepainting || !layer.begun {
        return Err(frame);
    }
    let index = layer.shimmers.len();
    layer.shimmers.push((frame, 1.));
    drop(layer);
    Ok(ShimmerSlot { host, index })
}

impl Opened {
    fn push(host: &Host) -> Self {
        OPEN.with(|open| open.borrow_mut().push(host.clone()));
        Opened
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        OPEN.with(|open| open.borrow_mut().pop());
    }
}

pub(super) fn open_host() -> Option<Host> {
    OPEN.with(|open| open.borrow().last().cloned())
}

pub struct OrbLayer {
    id: ElementId,
    child: AnyElement,
}

pub fn layer(id: impl Into<ElementId>, child: impl IntoElement) -> OrbLayer {
    OrbLayer {
        id: id.into(),
        child: child.into_any_element(),
    }
}

impl IntoElement for OrbLayer {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

fn host_of(global_id: Option<&GlobalElementId>, window: &mut Window) -> Host {
    window.with_element_state::<Host, _>(global_id.expect("an orb layer has an id"), |host, _| {
        let host = host.unwrap_or_default();
        (host.clone(), host)
    })
}

fn merge_rate(current: Option<Rate>, next: Rate) -> Option<Rate> {
    Some(match (current, next) {
        (Some(Rate::Smooth), _) | (_, Rate::Smooth) => Rate::Smooth,
        (Some(Rate::Half), _) | (_, Rate::Half) => Rate::Half,
        _ => Rate::Low,
    })
}

fn lease(host: &Host, cx: &mut App) {
    let mut layer = host.borrow_mut();
    let pose = still(cx);
    let now = seconds(cx);
    let mut rate = (!layer.shimmers.is_empty()).then_some(Rate::Smooth);
    let mut busy = false;
    for slot in &layer.slots {
        let track = slot.track.peek();
        let clock = now + slot.phase;
        if let Some(next) = lease_rate(track.as_ref(), &slot.request, clock) {
            rate = merge_rate(rate, next);
        }
        busy |= reduced_hold(pose, track.as_ref(), &slot.request, clock);
    }
    let holds_still = if busy { capturing(cx) } else { pose.is_some() };
    let Some(rate) = rate.or(busy.then_some(Rate::Low)).filter(|_| !holds_still) else {
        return;
    };
    let ticker = layer.ticker.get_or_insert_with(|| cx.new(|_| Ticker));
    let _tracked_by_this_window = ticker.read(cx);
    lease_for(ticker.entity_id(), rate, cx);
}

impl Element for OrbLayer {
    type RequestLayoutState = Host;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        global_id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Host) {
        let host = host_of(global_id, window);
        let _opened = Opened::push(&host);
        (self.child.request_layout(window, cx), host)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        host: &mut Host,
        window: &mut Window,
        cx: &mut App,
    ) {
        {
            let mut layer = host.borrow_mut();
            layer.prepainting = true;
            layer.begun = false;
        }
        {
            let _opened = Opened::push(host);
            self.child.prepaint(window, cx);
        }
        {
            host.borrow_mut().prepainting = false;
        }
        lease(host, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        host: &mut Host,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
        let base = window.element_opacity();
        if base <= 0. {
            return;
        }
        let now = seconds(cx);
        let still = still(cx).is_some();
        let active_theme = theme(cx);
        let palette = orb_palette(cx);
        let configured = Inks::for_palette(active_theme, palette);
        let tinted = Inks::tinted(active_theme);
        let mut layer = host.borrow_mut();
        let Layer {
            slots, occluders, ..
        } = &mut *layer;
        for slot in slots.iter() {
            let request = Request {
                still,
                ..slot.request
            };
            let clock = now + slot.phase;
            let mut track = slot.track.started(&request, clock);
            let visible = slot.mask.bounds.intersect(&slot.bounds);
            if visible.is_empty() {
                continue;
            }
            let custom;
            let inks = if let Some(override_palette) = slot.palette {
                custom = Inks::for_palette(active_theme, override_palette);
                &custom
            } else if slot.tinted {
                &tinted
            } else {
                &configured
            };
            track.frame(&request, clock, inks);
            let drawn_in = square(slot.bounds, track.shown());
            let (drawn, order) = track.drawn();
            let above = &occluders[slot.occluder_from.min(occluders.len())..];
            let unoccluded = above.iter().all(|o| visible.intersect(o).is_empty());
            window.with_element_opacity(Some(slot.opacity / base), |window| {
                if unoccluded {
                    window.with_content_mask(Some(ContentMask { bounds: visible }), |window| {
                        paint(drawn, order, drawn_in, window);
                    });
                } else {
                    for bounds in uncovered(visible, above) {
                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            paint(drawn, order, drawn_in, window);
                        });
                    }
                }
            });
        }
        for (frame, opacity) in &layer.shimmers {
            let band = shimmer_band(frame.spread, cx);
            window.with_element_opacity(Some(*opacity / base), |window| {
                for bounds in
                    uncovered(frame.mask.bounds.intersect(&frame.bounds), &layer.occluders)
                {
                    window.with_content_mask(Some(ContentMask { bounds }), |window| {
                        frame.paint(band, window);
                    });
                }
            });
        }
    }
}

fn uncovered(visible: Bounds<Pixels>, occluders: &[Bounds<Pixels>]) -> Vec<Bounds<Pixels>> {
    let mut open = vec![visible];
    for occluder in occluders {
        open = open
            .into_iter()
            .flat_map(|area| {
                let covered = area.intersect(occluder);
                if covered.is_empty() {
                    return vec![area];
                }
                let left = area.left();
                let (right, bottom) = (area.right(), area.bottom());
                [
                    Bounds::from_corners(area.origin, gpui::point(right, covered.top())),
                    Bounds::from_corners(
                        gpui::point(left, covered.bottom()),
                        gpui::point(right, bottom),
                    ),
                    Bounds::from_corners(
                        gpui::point(left, covered.top()),
                        gpui::point(covered.left(), covered.bottom()),
                    ),
                    Bounds::from_corners(
                        gpui::point(covered.right(), covered.top()),
                        gpui::point(right, covered.bottom()),
                    ),
                ]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect()
            })
            .collect();
    }
    open
}

pub struct LayerRoot(AnyElement);

pub fn layer_root(child: impl IntoElement) -> LayerRoot {
    LayerRoot(child.into_any_element())
}

impl IntoElement for LayerRoot {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for LayerRoot {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.0.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(host) = open_host() {
            let mut layer = host.borrow_mut();
            layer.begun = true;
            layer.slots.clear();
            layer.shimmers.clear();
            layer.occluders.clear();
            layer
                .tracks
                .retain(|_, hosted| std::mem::take(&mut hosted.shown));
        }
        self.0.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.0.paint(window, cx);
    }
}

pub(super) enum Placed {
    Slot(usize),
    Fallback(AnyElement),
}

pub(super) struct Hosted {
    host: Host,
    id: ElementId,
    request: Request,
    side: Pixels,
    track: Option<OrbTrack>,
    phase: f64,
    fallback: Option<super::Orb>,
}

impl Hosted {
    pub(super) fn new(host: Host, orb: super::Orb, request: Request) -> Self {
        Self {
            host,
            id: orb.id.clone(),
            request,
            track: orb.track.clone(),
            side: orb.size,
            phase: orb.phase,
            fallback: Some(orb),
        }
    }
}

impl IntoElement for Hosted {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Hosted {
    type RequestLayoutState = ();
    type PrepaintState = Placed;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = Style {
            size: size(self.side.into(), self.side.into()),
            flex_shrink: 0.,
            ..Style::default()
        };
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Placed {
        let mut layer = self.host.borrow_mut();
        if layer.prepainting {
            debug_assert!(
                layer.begun,
                "a view under orb::layer must wrap its root in orb::layer_root, or an orb it stops drawing keeps painting"
            );
            let track = match &self.track {
                Some(track) => track.clone(),
                None => layer.show_track(global_id),
            };
            let occluder_from = layer.occluders.len();
            let (palette, tinted) = self
                .fallback
                .as_ref()
                .map_or((None, false), |orb| (orb.palette, orb.tinted));
            layer.slots.push(Slot {
                track,
                request: self.request,
                palette,
                tinted,
                bounds,
                mask: window.content_mask(),
                opacity: 1.,
                phase: self.phase,
                occluder_from,
            });
            return Placed::Slot(layer.slots.len() - 1);
        }
        let mut orb = self.fallback.take().expect("an orb prepaints once a frame");
        if orb.track.is_none() {
            orb.track = Some(layer.show_track(global_id));
        }
        drop(layer);
        let mut orb = orb.into_any_element();
        orb.layout_as_root(bounds.size.map(AvailableSpace::Definite), window, cx);
        orb.prepaint_at(bounds.origin, window, cx);
        Placed::Fallback(orb)
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        placed: &mut Placed,
        window: &mut Window,
        cx: &mut App,
    ) {
        match placed {
            Placed::Slot(index) => {
                self.host.borrow_mut().slots[*index].opacity = window.element_opacity();
            }
            Placed::Fallback(orb) => orb.paint(window, cx),
        }
    }
}

pub struct Occluding(AnyElement);

pub fn occluding(child: impl IntoElement) -> Occluding {
    Occluding(child.into_any_element())
}

impl IntoElement for Occluding {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Occluding {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.0.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(host) = open_host() {
            let mut layer = host.borrow_mut();
            if layer.prepainting {
                layer.occluders.push(bounds);
            }
        }
        self.0.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.0.paint(window, cx);
    }
}
