use std::time::Duration;

use gpui::{
    Context, IntoElement, ParentElement, Render, Styled, TestAppContext, VisualTestContext, Window,
    div,
};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::motion::{TICK, running};
use minicode_ui::status_dot::status_dot;

struct Machine {
    pulsing: bool,
}

impl Render for Machine {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        div().relative().size_4().child(status_dot(
            "machine-dot",
            theme.text_tertiary,
            theme.bg,
            self.pulsing,
        ))
    }
}

fn open(pulsing: bool, cx: &mut TestAppContext) -> &mut VisualTestContext {
    let (_, cx) = cx.add_window_view(move |_, _| Machine { pulsing });
    cx.run_until_parked();
    assert!(cx.debug_bounds("machine-dot").is_some(), "the dot is drawn");
    cx
}

mod status_dot {
    use super::*;

    #[gpui::test]
    fn a_connecting_dot_pulses_on_the_motion_clock(cx: &mut TestAppContext) {
        let cx = open(true, cx);
        assert!(cx.update(|_, cx| running(cx)));
    }

    #[gpui::test]
    fn a_settled_dot_stays_still_and_leases_no_frame(cx: &mut TestAppContext) {
        let cx = open(false, cx);
        assert!(!cx.update(|_, cx| running(cx)));
    }

    #[gpui::test]
    fn under_reduced_motion_a_connecting_dot_stays_still(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let cx = open(true, cx);
        assert!(!cx.update(|_, cx| running(cx)));
    }

    #[gpui::test]
    fn a_pulsing_dot_redraws_the_window_at_the_motion_clocks_rate_not_the_displays(
        cx: &mut TestAppContext,
    ) {
        let cx = open(true, cx);
        gpui::frame_stats::enable();
        let _before = gpui::frame_stats::take();
        let vsync = Duration::from_secs(1) / 120;
        let mut display_rate_requests = 0;
        for _ in 0..120 {
            cx.executor().advance_clock(vsync);
            display_rate_requests += cx.update(|window, cx| window.simulate_next_frame(cx));
            cx.run_until_parked();
        }
        let frames = gpui::frame_stats::take().frames;
        let ticks = (Duration::from_secs(1).as_millis() / TICK.as_millis()) as u32;
        assert!(
            display_rate_requests == 0 && (ticks - 1..=ticks + 1).contains(&frames),
            "one second of a 120 Hz display drew {frames} frames, {display_rate_requests} of them asked for the next display frame; the motion clock ticks {ticks} times"
        );
    }
}
