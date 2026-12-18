use std::time::Duration;

use gpui::{
    Context, Entity, InteractiveElement, IntoElement, ParentElement, Render, Styled,
    TestAppContext, VisualTestContext, Window, div, px,
};
use minicode_ui::reorder::{ENTER, ENTER_RISE, GLIDE, REORDER, REORDER_EASE, ReorderMotion};

const ROW: f32 = 20.;

struct Host {
    ids: Vec<String>,
    motion: ReorderMotion,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.motion.order(&self.ids);
        let rows = self.ids.iter().map(|id| {
            let selector = format!("row-{id}");
            self.motion.row(
                id.clone(),
                div()
                    .h(px(ROW))
                    .debug_selector(move || selector.clone())
                    .child(id.clone()),
            )
        });
        div()
            .pt(px(40.))
            .child(self.motion.list(div().flex().flex_col().children(rows)))
    }
}

fn ids(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

fn open<'a>(
    cx: &'a mut TestAppContext,
    names: &[&str],
) -> (Entity<Host>, &'a mut VisualTestContext) {
    open_with(cx, names, ReorderMotion::default())
}

fn open_with<'a>(
    cx: &'a mut TestAppContext,
    names: &[&str],
    motion: ReorderMotion,
) -> (Entity<Host>, &'a mut VisualTestContext) {
    let (host, cx) = cx.add_window_view(|_, _| Host {
        ids: ids(names),
        motion,
    });
    cx.run_until_parked();
    (host, cx)
}

fn show(cx: &mut VisualTestContext, host: &Entity<Host>, names: &[&str]) {
    host.update(cx, |host, cx| {
        host.ids = ids(names);
        cx.notify();
    });
    cx.run_until_parked();
}

fn top(cx: &mut VisualTestContext, id: &str) -> f32 {
    let selector: &'static str = Box::leak(format!("row-{id}").into_boxed_str());
    f32::from(cx.debug_bounds(selector).expect("the row is drawn").top())
}

fn redraw_at(cx: &mut VisualTestContext, host: &Entity<Host>, elapsed: Duration) {
    cx.executor().advance_clock(elapsed);
    host.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
}

#[gpui::test]
fn swapped_rows_start_where_they_were_and_ease_into_their_new_places(cx: &mut TestAppContext) {
    let (host, cx) = open(cx, &["a", "b", "c"]);
    let (a, b) = (top(cx, "a"), top(cx, "b"));
    show(cx, &host, &["b", "a", "c"]);
    assert_eq!(
        top(cx, "b"),
        b,
        "the row moving up is still drawn at its old place"
    );
    assert_eq!(top(cx, "a"), a);

    let half = REORDER / 2;
    redraw_at(cx, &host, half);
    let travelled = REORDER_EASE.at(0.5) * ROW;
    assert!(
        (top(cx, "b") - (b - travelled)).abs() <= 1.,
        "{}",
        top(cx, "b")
    );
    assert!(
        (top(cx, "a") - (a + travelled)).abs() <= 1.,
        "{}",
        top(cx, "a")
    );

    redraw_at(cx, &host, REORDER - half);
    assert_eq!((top(cx, "b"), top(cx, "a")), (a, b), "both land exactly");
}

#[gpui::test]
fn a_row_joining_the_list_moves_nothing(cx: &mut TestAppContext) {
    let (host, cx) = open(cx, &["a", "b"]);
    let first = top(cx, "a");
    show(cx, &host, &["c", "a", "b"]);
    assert_eq!(
        top(cx, "a"),
        first + ROW,
        "a membership change is not a reorder"
    );
}

#[gpui::test]
fn reduced_motion_puts_reordered_rows_in_place_at_once(cx: &mut TestAppContext) {
    let (host, cx) = open(cx, &["a", "b"]);
    cx.update(|_, cx| cx.set_reduce_motion(true));
    let first = top(cx, "a");
    show(cx, &host, &["b", "a"]);
    assert_eq!((top(cx, "b"), top(cx, "a")), (first, first + ROW));
}

fn lifted(cx: &mut VisualTestContext, host: &Entity<Host>, id: &str) -> bool {
    host.update(cx, |host, _| host.motion.lifted(id))
}

#[gpui::test]
fn a_gliding_list_fades_a_new_row_in_and_slides_the_rows_below_down(cx: &mut TestAppContext) {
    let (host, cx) = open_with(cx, &["a", "b"], ReorderMotion::gliding());
    let (a, b) = (top(cx, "a"), top(cx, "b"));
    show(cx, &host, &["c", "a", "b"]);
    assert_eq!(
        top(cx, "c"),
        a - ENTER_RISE,
        "the new row starts above its place"
    );
    assert_eq!(
        (top(cx, "a"), top(cx, "b")),
        (a, b),
        "the rows below start where they were"
    );
    assert!(!lifted(cx, &host, "a"), "rows pushed down are not lifted");

    redraw_at(cx, &host, ENTER.max(GLIDE));
    assert_eq!(
        (top(cx, "c"), top(cx, "a"), top(cx, "b")),
        (a, a + ROW, b + ROW)
    );
}

#[gpui::test]
fn a_gliding_row_that_jumps_up_is_lifted_until_it_lands(cx: &mut TestAppContext) {
    let (host, cx) = open_with(cx, &["a", "b", "c"], ReorderMotion::gliding());
    let (a, c) = (top(cx, "a"), top(cx, "c"));
    show(cx, &host, &["c", "a", "b"]);
    assert_eq!(top(cx, "c"), c, "the row starts at its old place");
    assert!(lifted(cx, &host, "c"));
    assert!(!lifted(cx, &host, "a") && !lifted(cx, &host, "b"));

    redraw_at(cx, &host, GLIDE / 2);
    let halfway = top(cx, "c");
    assert!(halfway < c && halfway > a, "{halfway}");
    assert!(lifted(cx, &host, "c"));

    redraw_at(cx, &host, GLIDE);
    assert_eq!(top(cx, "c"), a, "it lands exactly");
    assert!(!lifted(cx, &host, "c"), "it drops once it lands");
}

#[gpui::test]
fn a_forgotten_gliding_list_shows_its_next_order_at_once(cx: &mut TestAppContext) {
    let (host, cx) = open_with(cx, &["a", "b"], ReorderMotion::gliding());
    let first = top(cx, "a");
    host.update(cx, |host, _| host.motion.forget());
    show(cx, &host, &["c", "b", "a"]);
    assert_eq!(
        (top(cx, "c"), top(cx, "b"), top(cx, "a")),
        (first, first + ROW, first + 2. * ROW)
    );
    assert!(!lifted(cx, &host, "a"));
}

#[gpui::test]
fn a_gliding_list_that_fills_from_empty_shows_its_rows_at_once(cx: &mut TestAppContext) {
    let (host, cx) = open_with(cx, &[], ReorderMotion::gliding());
    show(cx, &host, &["a", "b"]);
    let first = top(cx, "a");
    assert_eq!(top(cx, "b"), first + ROW);
    redraw_at(cx, &host, ENTER);
    assert_eq!(top(cx, "a"), first, "nothing rose into place");
}

#[gpui::test]
fn a_gliding_row_redraws_only_its_list_owner_each_frame(cx: &mut TestAppContext) {
    let (host, cx) = open_with(cx, &["a", "b", "c"], ReorderMotion::gliding());
    show(cx, &host, &["c", "a", "b"]);
    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    for _ in 0..10 {
        cx.executor().advance_clock(GLIDE / 10);
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
    }
    let stats = gpui::frame_stats::take();
    assert!(stats.frames > 0, "the row glides");
    assert_eq!(
        (stats.layout_frames, stats.refresh_frames),
        (0, 0),
        "a glide step moves a drawn row and resizes nothing: {} frames",
        stats.frames
    );
}
