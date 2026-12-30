use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    Context, IntoElement, ParentElement, Render, Styled, TestAppContext, VisualTestContext, Window,
    WindowVisibility, div, prelude::*,
};
use minicode_ui::motion::{HIDDEN_TICK, Pose, Rate, Still, TICK, looping, running};

const PERIOD: Duration = Duration::from_secs(1);

struct Spinner {
    spinning: bool,
    renders: Rc<Cell<usize>>,
    poses: Rc<RefCell<Vec<Pose>>>,
}

impl Render for Spinner {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.renders.set(self.renders.get() + 1);
        let poses = self.poses.clone();
        div().size_4().when(self.spinning, |spinner| {
            spinner.child(looping("spin", PERIOD, Rate::Smooth, move |pose| {
                poses.borrow_mut().push(pose);
                div()
            }))
        })
    }
}

struct Opened<'a> {
    view: gpui::Entity<Spinner>,
    renders: Rc<Cell<usize>>,
    poses: Rc<RefCell<Vec<Pose>>>,
    cx: &'a mut VisualTestContext,
}

fn open(cx: &mut TestAppContext) -> Opened<'_> {
    let renders = Rc::new(Cell::new(0));
    let poses = Rc::new(RefCell::new(Vec::new()));
    let (view, cx) = cx.add_window_view(|_, _| Spinner {
        spinning: true,
        renders: renders.clone(),
        poses: poses.clone(),
    });
    cx.run_until_parked();
    Opened {
        view,
        renders,
        poses,
        cx,
    }
}

fn wait(cx: &mut VisualTestContext, duration: Duration) {
    cx.executor().advance_clock(duration);
    cx.run_until_parked();
}

fn frames_requested(cx: &mut VisualTestContext) -> usize {
    cx.update(|window, cx| window.simulate_next_frame(cx))
}

struct Hideable {
    hidden: bool,
}

impl Render for Hideable {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .when(self.hidden, |holder| holder.hidden())
            .child(looping("breath", PERIOD, Rate::Low, |_| div().size_4()))
    }
}

struct Busy;

impl Render for Busy {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().child(looping("busy", PERIOD, Rate::Smooth, |_| div()).busy())
    }
}

struct RunningPill;

impl Render for RunningPill {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().child(minicode_ui::glass_pill::glass_pill(
            "running",
            true,
            div().child("Overview"),
            cx,
        ))
    }
}

mod motion {
    use super::*;

    #[gpui::test]
    fn a_loop_repaints_on_the_clock_and_requests_no_frame_once_its_last_lease_ends(
        cx: &mut TestAppContext,
    ) {
        let Opened {
            view,
            renders,
            poses,
            cx,
        } = open(cx);
        let first = renders.get();
        wait(cx, TICK * 3);
        assert_eq!(
            renders.get() - first,
            3,
            "a leased view repaints on each tick"
        );
        assert!(matches!(poses.borrow().last(), Some(Pose::Moving(_))));

        view.update(cx, |view, cx| {
            view.spinning = false;
            cx.notify();
        });
        cx.run_until_parked();
        wait(cx, TICK * 3);
        let parked = renders.get();
        assert!(!cx.update(|_, cx| running(cx)), "the clock parks");
        wait(cx, TICK * 30);
        assert_eq!(renders.get(), parked, "a parked clock repaints nothing");
        assert_eq!(frames_requested(cx), 0, "an idle window asks for no frame");
    }

    #[gpui::test]
    fn a_hidden_window_draws_no_loop_frame_and_resumes_once_shown(cx: &mut TestAppContext) {
        let Opened { renders, cx, .. } = open(cx);
        cx.simulate_visibility_change(WindowVisibility::Hidden);
        cx.run_until_parked();
        let hidden = renders.get();
        wait(cx, HIDDEN_TICK * 4);
        assert_eq!(renders.get(), hidden, "nothing repaints while hidden");
        assert!(cx.update(|_, cx| running(cx)), "the loop keeps its lease");

        cx.simulate_visibility_change(WindowVisibility::Visible);
        cx.run_until_parked();
        let shown = renders.get();
        wait(cx, HIDDEN_TICK + TICK * 2);
        assert!(renders.get() > shown, "the loop moves again once shown");
    }

    #[gpui::test]
    fn a_loop_nothing_displays_parks_the_clock_until_it_is_shown(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, _| Hideable { hidden: true });
        wait(cx, TICK * 8);
        assert!(
            !cx.update(|_, cx| running(cx)),
            "an undisplayed loop kept the clock running"
        );
        view.update(cx, |view, cx| {
            view.hidden = false;
            cx.notify();
        });
        wait(cx, TICK * 8);
        assert!(
            cx.update(|_, cx| running(cx)),
            "a displayed loop must breathe"
        );
        view.update(cx, |view, cx| {
            view.hidden = true;
            cx.notify();
        });
        wait(cx, TICK * 8);
        assert!(!cx.update(|_, cx| running(cx)), "the clock parks again");
    }

    #[gpui::test]
    fn reduced_motion_holds_the_loop_still_and_leases_nothing(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let Opened {
            renders, poses, cx, ..
        } = open(cx);
        let first = renders.get();
        wait(cx, TICK * 10);
        assert_eq!(renders.get(), first);
        assert_eq!(poses.borrow().last(), Some(&Pose::Still(Still::Reduced)));
        assert!(!cx.update(|_, cx| running(cx)));
        assert_eq!(frames_requested(cx), 0);
    }

    fn busy_turning(cx: &mut TestAppContext) -> bool {
        let (_, window) = cx.add_window_view(|_, _| Busy);
        window.run_until_parked();
        window.update(|_, cx| running(cx))
    }

    #[gpui::test]
    fn a_busy_loop_keeps_moving_under_reduced_motion(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        assert!(busy_turning(cx));
    }

    #[gpui::test]
    fn a_running_glass_pill_keeps_its_orbit_moving(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_global(minicode_theme::derive_theme(
                &minicode_theme::DEFAULT_APPEARANCE,
            ))
        });
        let (_, cx) = cx.add_window_view(|_, _| RunningPill);
        cx.run_until_parked();
        assert!(cx.update(|_, cx| running(cx)));
    }

    #[gpui::test]
    fn a_capture_holds_a_busy_loop_still(cx: &mut TestAppContext) {
        cx.update(minicode_ui::screenshot::enter_capture_mode);
        assert!(!busy_turning(cx));
    }

    #[gpui::test]
    fn a_capture_holds_the_loop_still_and_leases_nothing(cx: &mut TestAppContext) {
        cx.update(minicode_ui::screenshot::enter_capture_mode);
        let Opened {
            renders, poses, cx, ..
        } = open(cx);
        let first = renders.get();
        wait(cx, TICK * 10);
        assert_eq!(renders.get(), first);
        assert_eq!(poses.borrow().last(), Some(&Pose::Still(Still::Capture)));
        assert_eq!(frames_requested(cx), 0);
    }
}
