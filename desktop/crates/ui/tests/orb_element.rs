use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Render, Styled, TestAppContext,
    VisualTestContext, Window, div, px,
};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::orb::{HOLD, Orb, OrbFamily, OrbState, OrbStyle, orb_family};

struct Row {
    state: OrbState,
    then_idle: bool,
}

impl Render for Row {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut orb = Orb::new("orb").state(self.state).family(orb_family(cx));
        if self.then_idle {
            orb = orb.then_idle();
        }
        div().flex().child(orb).child(
            div()
                .debug_selector(|| "after".into())
                .w(px(10.))
                .h(px(10.)),
        )
    }
}

struct Counted {
    state: OrbState,
    renders: Rc<Cell<usize>>,
}

impl Render for Counted {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.renders.set(self.renders.get() + 1);
        div().child(Orb::new("counted").state(self.state))
    }
}

fn open(cx: &mut TestAppContext, state: OrbState, then_idle: bool) -> &mut VisualTestContext {
    cx.update(|cx| cx.set_global(derive_theme(&DEFAULT_APPEARANCE)));
    let (_, cx) = cx.add_window_view(|_, _| Row { state, then_idle });
    cx.run_until_parked();
    cx
}

fn turning(cx: &mut VisualTestContext) -> bool {
    cx.update(|_, cx| minicode_ui::motion::running(cx))
}

#[gpui::test]
fn the_orb_takes_a_14_px_square_by_default(cx: &mut TestAppContext) {
    let cx = open(cx, OrbState::Working, false);
    let after = cx.debug_bounds("after").expect("the element after the orb");
    assert_eq!(after.origin.x, px(14.));
}

#[gpui::test]
fn the_orb_turns_on_the_motion_clock(cx: &mut TestAppContext) {
    let cx = open(cx, OrbState::Working, false);
    assert!(turning(cx));
}

#[gpui::test]
fn idle_keeps_breathing_on_the_motion_clock(cx: &mut TestAppContext) {
    let cx = open(cx, OrbState::Idle, false);
    assert!(turning(cx));
}

#[gpui::test]
fn under_reduced_motion_the_orb_holds_still_and_asks_for_no_frames(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    for state in [OrbState::Working, OrbState::Idle] {
        let cx = open(cx, state, false);
        assert!(!turning(cx), "{state:?}");
    }
}

#[gpui::test]
fn under_reduced_motion_done_then_idle_ticks_only_until_its_hold_ends(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let cx = open(cx, OrbState::Done, true);
    assert!(turning(cx), "the hold needs a frame when it ends");
    cx.executor()
        .advance_clock(Duration::from_secs_f64(HOLD + 0.5));
    cx.run_until_parked();
    assert!(!turning(cx), "after the hold the idle orb holds still");
}

#[gpui::test]
fn while_capturing_the_orb_holds_its_pose_and_asks_for_none(cx: &mut TestAppContext) {
    cx.update(minicode_ui::screenshot::enter_capture_mode);
    let cx = open(cx, OrbState::Working, false);
    assert!(!turning(cx));
}

fn renders_in_a_second(cx: &mut VisualTestContext, renders: &Rc<Cell<usize>>) -> usize {
    let before = renders.get();
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    renders.get() - before
}

#[gpui::test]
fn a_resting_orb_slows_its_view_from_its_first_frame(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_global(derive_theme(&DEFAULT_APPEARANCE)));
    let renders = Rc::new(Cell::new(0));
    let (view, cx) = cx.add_window_view(|_, _| Counted {
        state: OrbState::Idle,
        renders: renders.clone(),
    });
    cx.run_until_parked();
    renders_in_a_second(cx, &renders);
    let idle = renders_in_a_second(cx, &renders);
    view.update(cx, |view, cx| {
        view.state = OrbState::Working;
        cx.notify();
    });
    let working = renders_in_a_second(cx, &renders);
    assert!(
        idle <= 9 && working >= 28,
        "a 14 px orb renders its view {idle} times a second at rest and {working} while working"
    );
}

#[gpui::test]
fn a_resting_orb_slows_its_view_after_it_worked(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_global(derive_theme(&DEFAULT_APPEARANCE)));
    let renders = Rc::new(Cell::new(0));
    let (view, cx) = cx.add_window_view(|_, _| Counted {
        state: OrbState::Working,
        renders: renders.clone(),
    });
    cx.run_until_parked();
    renders_in_a_second(cx, &renders);
    view.update(cx, |view, cx| {
        view.state = OrbState::Idle;
        cx.notify();
    });
    renders_in_a_second(cx, &renders);
    let resting = renders_in_a_second(cx, &renders);
    assert!(
        resting <= 9,
        "a view whose orb worked and now rests renders {resting} times a second"
    );
}

#[gpui::test]
fn the_orb_style_global_picks_the_family(cx: &mut TestAppContext) {
    assert_eq!(cx.update(|cx| orb_family(cx)), OrbFamily::Dots);
    cx.update(|cx| cx.set_global(OrbStyle(OrbFamily::Lattice)));
    assert_eq!(cx.update(|cx| orb_family(cx)), OrbFamily::Lattice);
}
