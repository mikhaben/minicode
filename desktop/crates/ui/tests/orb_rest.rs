use std::time::Duration;

use gpui::{
    AnyElement, Bounds, Context, Entity, InteractiveElement, IntoElement, ParentElement, Pixels,
    Render, Styled, TestAppContext, VisualTestContext, Window, div, point, px, size,
};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::orb::{MORPH, Orb, OrbState, RESIZE, layer, layer_root};

const SLOT: f32 = 34.;
const REST: f32 = 24.;
const PAD: f32 = 8.;

struct Head {
    state: OrbState,
    hosted: bool,
}

impl Render for Head {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let row = div()
            .flex()
            .p(px(PAD))
            .child(
                Orb::new("head")
                    .state(self.state)
                    .size(px(SLOT))
                    .rest_size(px(REST)),
            )
            .child(
                div()
                    .debug_selector(|| "after".into())
                    .w(px(10.))
                    .h(px(10.)),
            );
        let page: AnyElement = if self.hosted {
            layer("orbs", layer_root(row)).into_any_element()
        } else {
            row.into_any_element()
        };
        div().size_full().child(page)
    }
}

fn open(
    cx: &mut TestAppContext,
    state: OrbState,
    hosted: bool,
) -> (Entity<Head>, &mut VisualTestContext) {
    cx.update(|cx| cx.set_global(derive_theme(&DEFAULT_APPEARANCE)));
    let (view, cx) = cx.add_window_view(|_, _| Head { state, hosted });
    cx.run_until_parked();
    (view, cx)
}

fn ask(view: &Entity<Head>, state: OrbState, cx: &mut VisualTestContext) {
    view.update(cx, |head, cx| {
        head.state = state;
        cx.notify();
    });
    cx.run_until_parked();
}

fn wait(cx: &mut VisualTestContext, seconds: f64) {
    cx.executor()
        .advance_clock(Duration::from_secs_f64(seconds));
    cx.run_until_parked();
}

fn held() -> Bounds<Pixels> {
    Bounds::new(point(px(PAD), px(PAD)), size(px(SLOT), px(SLOT)))
}

fn rest_square() -> Bounds<Pixels> {
    Bounds::centered_at(held().center(), size(px(REST), px(REST)))
}

fn painted(cx: &mut VisualTestContext) -> Bounds<Pixels> {
    cx.update(|window, _| {
        let scale = window.scale_factor();
        window
            .painted_quads()
            .iter()
            .map(|quad| {
                Bounds::new(
                    point(
                        px(quad.bounds.origin.x.0 / scale),
                        px(quad.bounds.origin.y.0 / scale),
                    ),
                    size(
                        px(quad.bounds.size.width.0 / scale),
                        px(quad.bounds.size.height.0 / scale),
                    ),
                )
            })
            .filter(|quad| quad.intersects(&held()))
            .reduce(|a, b| a.union(&b))
            .expect("the orb paints its dots")
    })
}

fn inside(inner: Bounds<Pixels>, outer: Bounds<Pixels>) -> bool {
    inner.left() >= outer.left()
        && inner.right() <= outer.right()
        && inner.top() >= outer.top()
        && inner.bottom() <= outer.bottom()
}

fn after_left(cx: &mut VisualTestContext) -> Pixels {
    cx.debug_bounds("after")
        .expect("the row after the orb")
        .left()
}

#[gpui::test]
fn an_idle_head_orb_paints_inside_its_rest_square_and_a_working_one_fills_its_unchanged_box(
    cx: &mut TestAppContext,
) {
    for hosted in [false, true] {
        let (view, cx) = open(cx, OrbState::Idle, hosted);
        let resting = painted(cx);
        assert!(
            inside(resting, rest_square()),
            "hosted {hosted}: idle paints {resting:?} inside {:?}",
            rest_square()
        );
        assert_eq!(after_left(cx), px(PAD + SLOT));
        ask(&view, OrbState::Working, cx);
        wait(cx, MORPH + RESIZE);
        let working = painted(cx);
        assert!(
            working.size.height > px(REST) && inside(working, held()),
            "hosted {hosted}: working paints {working:?} at full size"
        );
        assert_eq!(
            after_left(cx),
            px(PAD + SLOT),
            "the line beside the orb does not move"
        );
    }
}

#[gpui::test]
fn growing_from_rest_runs_on_the_gpui_clock(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, OrbState::Idle, false);
    let resting = painted(cx).size.height;
    ask(&view, OrbState::Working, cx);
    let start = painted(cx);
    assert!(
        inside(start, rest_square()),
        "the first frame after the ask still paints at rest: {start:?}"
    );
    wait(cx, RESIZE / 2.);
    let half = painted(cx).size.height;
    assert!(
        half > resting,
        "half way through, the orb has grown from {resting:?}: {half:?}"
    );
    wait(cx, MORPH);
    assert!(painted(cx).size.height > px(REST));
    ask(&view, OrbState::Idle, cx);
    wait(cx, MORPH + RESIZE);
    let settled = painted(cx);
    assert!(
        inside(settled, rest_square()),
        "back at rest after the shrink: {settled:?}"
    );
}

#[gpui::test]
fn under_reduced_motion_the_size_switches_at_once(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let (view, cx) = open(cx, OrbState::Idle, false);
    assert!(inside(painted(cx), rest_square()));
    ask(&view, OrbState::Working, cx);
    let working = painted(cx);
    assert!(
        working.size.height > px(REST),
        "a still orb grows without easing: {working:?}"
    );
    ask(&view, OrbState::Idle, cx);
    assert!(inside(painted(cx), rest_square()));
}
