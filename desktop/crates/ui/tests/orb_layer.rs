#![cfg(target_os = "macos")]

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyWindowHandle, AppContext, Context, Entity, HeadlessAppContext, IntoElement, ParentElement,
    Render, StyleRefinement, Styled, TestAppContext, VisualTestContext, Window, div, prelude::*,
    px, size,
};
use gpui_apple::{AppleTextSystem, metal_renderer::MetalHeadlessRenderer};
use image::RgbaImage;
use minicode_theme::{DEFAULT_APPEARANCE, Theme, derive_theme};
use minicode_ui::icon::IconAssets;
use minicode_ui::motion::running;
use minicode_ui::orb::{Orb, OrbFamily, OrbState, layer, layer_root, occluding};

const SIDE: f32 = 34.;
const BOX: f32 = 20.;

fn theme() -> Theme {
    derive_theme(&DEFAULT_APPEARANCE)
}

struct Pane {
    state: OrbState,
    shown: bool,
    covered: bool,
    faded: Option<f32>,
    shimmer: Option<String>,
    renders: Rc<Cell<usize>>,
}

impl Pane {
    fn new(state: OrbState, renders: &Rc<Cell<usize>>) -> Self {
        Self {
            state,
            shown: true,
            covered: false,
            faded: None,
            shimmer: None,
            renders: renders.clone(),
        }
    }
}

fn held(orb: Orb, faded: Option<f32>) -> impl IntoElement {
    div()
        .size(px(SIDE))
        .when_some(faded, |held, faded| held.opacity(faded))
        .child(orb)
}

fn cover() -> impl IntoElement {
    div()
        .absolute()
        .left(px(8. + SIDE / 2.))
        .top(px(8. + SIDE / 4.))
        .size(px(BOX))
        .bg(theme().bg)
}

impl Render for Pane {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.renders.set(self.renders.get() + 1);
        layer_root(
            div()
                .relative()
                .size_full()
                .p(px(8.))
                .when(self.shown, |pane| {
                    if let Some(text) = &self.shimmer {
                        return pane.child(
                            div()
                                .w(px(140.))
                                .truncate()
                                .when_some(self.faded, |held, opacity| held.opacity(opacity))
                                .child(minicode_ui::sweep::shimmer(
                                    text.clone(),
                                    theme().text_faint,
                                    theme().text,
                                    theme().text_tertiary,
                                )),
                        );
                    }
                    pane.child(held(
                        Orb::new("compared-orb")
                            .state(self.state)
                            .family(OrbFamily::Lattice)
                            .size(px(SIDE)),
                        self.faded,
                    ))
                })
                .when(self.covered, |pane| pane.child(occluding(cover()))),
        )
    }
}

struct Root {
    pane: Entity<Pane>,
    renders: Rc<Cell<usize>>,
}

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.renders.set(self.renders.get() + 1);
        div().size_full().bg(theme().bg).child(layer(
            "orbs",
            self.pane
                .clone()
                .cached(StyleRefinement::default().size_full()),
        ))
    }
}

struct Direct {
    state: OrbState,
    covered: bool,
    faded: Option<f32>,
}

impl Render for Direct {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(theme().bg)
            .relative()
            .p(px(8.))
            .child(held(
                Orb::new("compared-orb")
                    .state(self.state)
                    .family(OrbFamily::Lattice)
                    .size(px(SIDE)),
                self.faded,
            ))
            .when(self.covered, |pane| pane.child(cover()))
    }
}

struct Opened<'a> {
    pane: Entity<Pane>,
    pane_renders: Rc<Cell<usize>>,
    root_renders: Rc<Cell<usize>>,
    cx: &'a mut VisualTestContext,
}

fn open(cx: &mut TestAppContext, state: OrbState) -> Opened<'_> {
    cx.update(|cx| cx.set_global(theme()));
    let pane_renders = Rc::new(Cell::new(0));
    let root_renders = Rc::new(Cell::new(0));
    let pane = cx.new(|_| Pane::new(state, &pane_renders));
    let (_, cx) = cx.add_window_view({
        let (pane, root_renders) = (pane.clone(), root_renders.clone());
        move |_, _| Root {
            pane,
            renders: root_renders,
        }
    });
    cx.run_until_parked();
    Opened {
        pane,
        pane_renders,
        root_renders,
        cx,
    }
}

fn wait(cx: &mut VisualTestContext, duration: Duration) {
    cx.executor().advance_clock(duration);
    cx.run_until_parked();
}

fn dots(cx: &mut VisualTestContext) -> Vec<(f32, f32)> {
    cx.update(|window, _| {
        window
            .painted_quads()
            .into_iter()
            .filter(|quad| quad.bounds.size.width.0 < SIDE)
            .map(|quad| (quad.bounds.origin.x.0, quad.bounds.origin.y.0))
            .collect()
    })
}

#[gpui::test]
fn a_hosted_orb_moves_while_the_cached_view_holding_it_never_renders(cx: &mut TestAppContext) {
    let Opened {
        pane_renders,
        root_renders,
        cx,
        ..
    } = open(cx, OrbState::Idle);
    let first = dots(cx);
    let (pane_before, root_before) = (pane_renders.get(), root_renders.get());
    wait(cx, Duration::from_millis(1250));
    assert_eq!(
        pane_renders.get(),
        pane_before,
        "an orb tick re-rendered the cached view that holds it"
    );
    assert!(
        root_renders.get() - root_before >= 15,
        "the layer's view ticks at the resting rate: {} renders",
        root_renders.get() - root_before
    );
    assert!(!first.is_empty(), "the layer paints the hosted orb's dots");
    assert_ne!(dots(cx), first, "the hosted orb breathes");
}

#[gpui::test]
fn a_hosted_shimmer_ticks_smoothly_without_rendering_its_cached_pane(cx: &mut TestAppContext) {
    let Opened {
        pane,
        pane_renders,
        root_renders,
        cx,
    } = open(cx, OrbState::Idle);
    pane.update(cx, |pane, cx| {
        pane.shimmer = Some("Running command…".into());
        cx.notify();
    });
    cx.run_until_parked();
    wait(cx, minicode_ui::motion::TICK * 4);
    let before = (pane_renders.get(), root_renders.get());
    wait(cx, minicode_ui::motion::TICK * 10);
    assert_eq!(
        pane_renders.get(),
        before.0,
        "the highlight re-rendered its cached pane"
    );
    assert_eq!(
        root_renders.get() - before.1,
        10,
        "the highlight skipped smooth ticks"
    );
    pane.update(cx, |pane, cx| {
        pane.shown = false;
        cx.notify();
    });
    cx.run_until_parked();
    wait(cx, Duration::from_millis(500));
    assert!(
        !cx.update(|_, cx| running(cx)),
        "a removed highlight holds an animation lease"
    );
}

struct ShimmerRoot {
    pane: Entity<Pane>,
    hosted: bool,
}

impl Render for ShimmerRoot {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().bg(theme().bg).child(if self.hosted {
            layer(
                "shimmer",
                self.pane
                    .clone()
                    .cached(StyleRefinement::default().size_full()),
            )
            .into_any_element()
        } else {
            self.pane.clone().into_any_element()
        })
    }
}

fn shimmer_pixels(
    hosted: bool,
    covered: bool,
    faded: Option<f32>,
    reduced: bool,
    moved: Duration,
) -> RgbaImage {
    let mut cx = headless();
    cx.update(|cx| cx.set_reduce_motion(reduced));
    let pane = cx.update(|cx| {
        cx.new(|_| Pane {
            shimmer: Some("Running command…".into()),
            covered,
            faded,
            ..Pane::new(OrbState::Idle, &Rc::new(Cell::new(0)))
        })
    });
    let window = cx
        .open_window(size(px(180.), px(60.)), |_, cx| {
            cx.new(|_| ShimmerRoot { pane, hosted })
        })
        .expect("shimmer window")
        .into();
    draw(&mut cx, window);
    cx.advance_clock(moved);
    draw(&mut cx, window)
}

#[test]
fn retained_shimmer_matches_direct_pixels_through_clipping_opacity_and_reduced_motion() {
    for (covered, faded, reduced) in [
        (false, None, false),
        (true, None, false),
        (false, Some(0.4), false),
        (false, None, true),
    ] {
        let moved = Duration::from_millis(700);
        let hosted = shimmer_pixels(true, covered, faded, reduced, moved);
        let direct = shimmer_pixels(false, covered, faded, reduced, moved);
        assert!(
            hosted == direct,
            "hosted shimmer changed pixels: covered={covered}, opacity={faded:?}, reduced={reduced}"
        );
    }
    let before = shimmer_pixels(true, false, None, false, Duration::ZERO);
    let after = shimmer_pixels(true, false, None, false, Duration::from_millis(700));
    assert!(before != after, "the highlight never moved");
    if let Ok(out) = std::env::var("SHIMMER_CAPTURE_OUT") {
        std::fs::create_dir_all(&out).expect("capture directory");
        before
            .save(std::path::Path::new(&out).join("before.png"))
            .expect("save before");
        after
            .save(std::path::Path::new(&out).join("after.png"))
            .expect("save after");
    }
}

#[gpui::test]
fn an_orb_its_view_stops_drawing_leaves_no_paint_and_no_ticks(cx: &mut TestAppContext) {
    let Opened { pane, cx, .. } = open(cx, OrbState::Working);
    assert!(!dots(cx).is_empty());
    pane.update(cx, |pane, cx| {
        pane.shown = false;
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(dots(cx), Vec::new(), "a removed orb keeps painting");
    wait(cx, Duration::from_millis(500));
    assert!(
        !cx.update(|_, cx| running(cx)),
        "a removed orb keeps the clock running"
    );
}

#[gpui::test]
fn under_reduced_motion_a_hosted_orb_holds_still_and_asks_for_no_frames(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let Opened { cx, .. } = open(cx, OrbState::Working);
    let first = dots(cx);
    assert!(!first.is_empty());
    assert!(!cx.update(|_, cx| running(cx)));
    wait(cx, Duration::from_secs(1));
    assert_eq!(dots(cx), first);
}

fn headless() -> HeadlessAppContext {
    let mut cx = HeadlessAppContext::with_platform(
        Arc::new(AppleTextSystem::new()),
        Arc::new(IconAssets),
        || Ok(Some(Box::new(MetalHeadlessRenderer::new()))),
    );
    cx.allow_parking();
    cx.update(|cx| cx.set_global(theme()));
    cx
}

fn draw(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> RgbaImage {
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    })
    .expect("the orb window is open");
    cx.capture_screenshot(window).expect("orb image")
}

fn hosted(state: OrbState, covered: bool, moved: Duration) -> RgbaImage {
    hosted_faded(state, covered, None, moved)
}

fn hosted_faded(state: OrbState, covered: bool, faded: Option<f32>, moved: Duration) -> RgbaImage {
    let mut cx = headless();
    let renders = Rc::new(Cell::new(0));
    let pane = cx.update(|cx| {
        cx.new(|_| Pane {
            covered,
            faded,
            ..Pane::new(state, &renders)
        })
    });
    let window: AnyWindowHandle = cx
        .open_window(size(px(60.), px(60.)), move |_, cx| {
            cx.new(|_| Root {
                pane,
                renders: Rc::new(Cell::new(0)),
            })
        })
        .expect("hosted orb window")
        .into();
    draw(&mut cx, window);
    cx.advance_clock(moved);
    draw(&mut cx, window)
}

fn direct(state: OrbState, covered: bool, moved: Duration) -> RgbaImage {
    direct_faded(state, covered, None, moved)
}

fn direct_faded(state: OrbState, covered: bool, faded: Option<f32>, moved: Duration) -> RgbaImage {
    let mut cx = headless();
    let window: AnyWindowHandle = cx
        .open_window(size(px(60.), px(60.)), move |_, cx| {
            cx.new(|_| Direct {
                state,
                covered,
                faded,
            })
        })
        .expect("direct orb window")
        .into();
    draw(&mut cx, window);
    cx.advance_clock(moved);
    draw(&mut cx, window)
}

#[test]
fn a_hosted_orb_paints_the_pixels_a_direct_orb_paints() {
    for state in [OrbState::Working, OrbState::Idle, OrbState::Attention] {
        let moved = Duration::from_millis(700);
        assert!(
            hosted(state, false, moved) == direct(state, false, moved),
            "{state:?}"
        );
    }
}

fn difference(a: &RgbaImage, b: &RgbaImage) -> (usize, u8) {
    let gaps = a
        .pixels()
        .zip(b.pixels())
        .map(|(p, q)| (0..4).map(|c| p[c].abs_diff(q[c])).max().unwrap_or(0));
    gaps.fold((0, 0), |(apart, worst), gap| {
        (apart + usize::from(gap > 2), worst.max(gap))
    })
}

#[test]
fn an_occluder_hides_a_hosted_orb_as_content_drawn_over_it_would() {
    let moved = Duration::from_millis(400);
    let covered = hosted(OrbState::Working, true, moved);
    let drawn_over = direct(OrbState::Working, true, moved);
    let (apart, worst) = difference(&covered, &drawn_over);
    let pixels = (covered.width() * covered.height()) as usize;
    assert!(
        apart * 100 <= pixels && worst <= 32,
        "{apart} of {pixels} pixels differ by more than 2 levels, the worst by {worst}: the orb shows through its occluder"
    );
    assert!(covered != hosted(OrbState::Working, false, moved));
}

#[test]
fn a_hosted_orb_takes_the_opacity_of_what_holds_it() {
    let moved = Duration::from_millis(700);
    for faded in [0.4, 0.] {
        let hosted = hosted_faded(OrbState::Working, false, Some(faded), moved);
        let direct = direct_faded(OrbState::Working, false, Some(faded), moved);
        let (apart, worst) = difference(&hosted, &direct);
        assert!(
            hosted == direct,
            "under opacity {faded}, {apart} pixels differ by more than 2 levels, the worst by {worst}"
        );
    }
}

struct InsideOccluder;

impl Render for InsideOccluder {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().bg(theme().bg).child(layer(
            "occluder-orbs",
            layer_root(
                div().relative().size_full().p(px(8.)).child(occluding(
                    div().bg(theme().bg).p(px(4.)).child(
                        minicode_ui::orb::Orb::task(
                            "pill-task",
                            minicode_ui::orb::TaskMark::Working,
                        )
                        .family(OrbFamily::Matrix)
                        .size(px(16.)),
                    ),
                )),
            ),
        ))
    }
}

#[test]
fn a_hosted_orb_inside_an_occluder_still_paints_visibly() {
    let mut cx = headless();
    let window: AnyWindowHandle = cx
        .open_window(size(px(48.), px(48.)), |_, cx| cx.new(|_| InsideOccluder))
        .expect("occluder orb window")
        .into();
    let image = draw(&mut cx, window);
    let background = *image.get_pixel(0, 0);
    let painted = image.pixels().filter(|pixel| **pixel != background).count();
    assert!(
        painted > 20,
        "an orb inside orb::occluding must not be clipped by its own occluder (painted {painted} px)"
    );
}
