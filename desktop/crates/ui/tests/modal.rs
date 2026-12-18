use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    Context, IntoElement, Modifiers, MouseButton, ParentElement, Render, Styled, TestAppContext,
    VisualTestContext, Window, div, point, prelude::*, px,
};
use minicode_ui::modal::{
    BACKDROP_EASE, BACKDROP_IN, ENTER, LIFT, LIFT_EASE, Modal, ModalFocus, Motion, Phase,
    REDUCED_FADE, RISE, modal,
};

const EASE: [f32; 4] = [0.2, 0.8, 0.2, 1.];

struct Host {
    motion: Motion,
    phase: Phase,
    opening: u64,
    focus: ModalFocus,
    dismissed: Rc<Cell<usize>>,
}

impl Render for Host {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dismissed = self.dismissed.clone();
        let card = div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .debug_selector(|| "card".into())
                    .size(px(100.))
                    .bg(gpui::white())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
            );
        div().size_full().child(modal(
            window,
            cx,
            Modal {
                id: "photo".into(),
                scrim: gpui::black().opacity(0.5),
                ease: EASE,
                motion: self.motion,
                blur: None,
                phase: self.phase,
                opening: self.opening,
            },
            &self.focus,
            card,
            move |_, _| dismissed.set(dismissed.get() + 1),
        ))
    }
}

fn open(cx: &mut TestAppContext, reduced: bool) -> (Rc<Cell<usize>>, &mut VisualTestContext) {
    open_with(cx, reduced, Motion::Fade)
}

fn open_with(
    cx: &mut TestAppContext,
    reduced: bool,
    motion: Motion,
) -> (Rc<Cell<usize>>, &mut VisualTestContext) {
    cx.update(|cx| cx.set_reduce_motion(reduced));
    let dismissed = Rc::new(Cell::new(0));
    let shared = dismissed.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let focus = ModalFocus::new(cx);
        focus.focus(window, cx);
        Host {
            motion,
            phase: Phase::Entering,
            opening: 0,
            focus,
            dismissed: shared,
        }
    });
    cx.run_until_parked();
    (dismissed, cx)
}

fn settle(cx: &mut VisualTestContext) {
    cx.executor()
        .advance_clock(ENTER + Duration::from_millis(50));
    cx.run_until_parked();
    cx.update(|window, cx| window.simulate_next_frame(cx));
    cx.run_until_parked();
}

fn card_top(cx: &mut VisualTestContext) -> f32 {
    cx.debug_bounds("card").expect("the card").origin.y.as_f32()
}

mod modal {
    use super::*;

    #[gpui::test]
    fn a_new_opening_restarts_the_lift_and_leaving_has_its_own_epoch(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(false));
        let (host, cx) = cx.add_window_view(|_, cx| Host {
            motion: Motion::Lift,
            phase: Phase::Entering,
            opening: 0,
            focus: ModalFocus::new(cx),
            dismissed: Rc::new(Cell::new(0)),
        });
        settle(cx);
        assert_eq!(alphas(cx).1, 1.);
        host.update(cx, |host, cx| {
            host.phase = Phase::Leaving;
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(alphas(cx).1, 1.);
        settle(cx);
        assert_eq!(alphas(cx).1, 0.);
        host.update(cx, |host, cx| {
            host.phase = Phase::Entering;
            host.opening += 1;
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(alphas(cx).1, 0.);
        settle(cx);
        assert_eq!(alphas(cx).1, 1.);
    }

    #[gpui::test]
    fn it_covers_the_window_and_only_the_backdrop_or_escape_dismisses(cx: &mut TestAppContext) {
        let (dismissed, cx) = open(cx, false);
        settle(cx);
        let layer = cx.debug_bounds("photo-modal").expect("the modal layer");
        let viewport = cx.update(|window, _| window.viewport_size());
        assert_eq!(layer.size, viewport);
        let card = cx.debug_bounds("card").expect("the card");
        cx.simulate_click(card.center(), Modifiers::none());
        assert_eq!(dismissed.get(), 0, "a press on the content dismissed");
        cx.simulate_click(point(px(4.), px(4.)), Modifiers::none());
        assert_eq!(dismissed.get(), 1);
        cx.simulate_keystrokes("escape");
        assert_eq!(dismissed.get(), 2);
    }

    #[gpui::test]
    fn it_rises_into_place_then_asks_for_no_frame(cx: &mut TestAppContext) {
        let (_, cx) = open(cx, false);
        let start = card_top(cx);
        settle(cx);
        let rest = card_top(cx);
        assert!(
            (rest - start - RISE).abs() < 0.5,
            "start {start}, rest {rest}"
        );
        assert_eq!(cx.update(|window, cx| window.simulate_next_frame(cx)), 0);
    }

    #[gpui::test]
    fn under_reduced_motion_it_fades_without_rising_for_its_shorter_time(cx: &mut TestAppContext) {
        let (_, cx) = open(cx, true);
        let start = card_top(cx);
        assert!(cx.update(|window, cx| window.simulate_next_frame(cx)) > 0);
        cx.executor().advance_clock(REDUCED_FADE);
        cx.run_until_parked();
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
        assert_eq!(card_top(cx), start);
        assert_eq!(cx.update(|window, cx| window.simulate_next_frame(cx)), 0);
    }

    fn alphas(cx: &mut VisualTestContext) -> (f32, f32) {
        cx.update(|window, _| {
            let quads = window.painted_quads();
            let alpha = |white: bool| {
                quads
                    .iter()
                    .filter_map(|quad| quad.background.as_solid())
                    .map(|fill| fill.to_rgb())
                    .find(|fill| (fill.r > 0.5) == white)
                    .map_or(0., |fill| fill.a)
            };
            (alpha(false), alpha(true))
        })
    }

    #[gpui::test]
    fn the_lift_rises_from_below_into_place(cx: &mut TestAppContext) {
        let (_, cx) = open_with(cx, false, Motion::Lift);
        let start = card_top(cx);
        settle(cx);
        let rest = card_top(cx);
        assert!(
            (start - rest - RISE).abs() < 0.5,
            "the card starts {RISE} below its rest: start {start}, rest {rest}"
        );
    }

    #[gpui::test]
    fn the_lift_fades_the_card_on_its_curve_and_the_backdrop_on_ease_out_every_frame(
        cx: &mut TestAppContext,
    ) {
        let (_, cx) = open_with(cx, false, Motion::Lift);
        let frame = Duration::from_micros(16_667);
        let mut elapsed = Duration::ZERO;
        while elapsed < LIFT {
            elapsed += frame;
            cx.executor().advance_clock(frame);
            assert!(cx.update(|window, cx| window.simulate_next_frame(cx)) > 0);
            cx.run_until_parked();
            let (scrim, card) = alphas(cx);
            let card_share = LIFT_EASE.at(elapsed.as_secs_f32() / LIFT.as_secs_f32());
            let scrim_share = BACKDROP_EASE.at(elapsed.as_secs_f32() / BACKDROP_IN.as_secs_f32());
            assert!(
                (card - card_share).abs() < 0.02,
                "card at {elapsed:?}: {card}, CSS {card_share}"
            );
            assert!(
                (scrim - 0.5 * scrim_share).abs() < 0.02,
                "scrim at {elapsed:?}: {scrim}, CSS {}",
                0.5 * scrim_share
            );
        }
        assert_eq!(cx.update(|window, cx| window.simulate_next_frame(cx)), 0);
    }

    #[gpui::test]
    fn under_reduced_motion_the_lift_appears_at_once(cx: &mut TestAppContext) {
        let (_, cx) = open_with(cx, true, Motion::Lift);
        assert_eq!(alphas(cx), (0.5, 1.));
        assert_eq!(cx.update(|window, cx| window.simulate_next_frame(cx)), 0);
    }
}
