use std::time::Duration;
use std::{cell::Cell, rc::Rc};

use gpui::{
    AppContext, Context, InteractiveElement, IntoElement, Modifiers, MouseButton, ParentElement,
    Render, StatefulInteractiveElement, Styled, TestAppContext, VisualTestContext, Window, div,
    point, px,
};

struct Tip;

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().debug_selector(|| "tip".into()).child("Tip")
    }
}

struct Owner;

impl Render for Owner {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size(px(400.)).child(
            div()
                .id("owner")
                .size(px(100.))
                .tooltip(|_, cx| cx.new(|_| Tip).into()),
        )
    }
}

const PAST_THE_SHOW_DELAY: Duration = Duration::from_secs(2);

fn tip_shown(cx: &mut VisualTestContext) -> bool {
    cx.executor().advance_clock(PAST_THE_SHOW_DELAY);
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.debug_bounds("tip").is_some()
}

#[gpui::test]
fn a_press_keeps_a_pending_tooltip_down_until_the_pointer_leaves(cx: &mut TestAppContext) {
    let (_, cx) = cx.add_window_view(|_, _| Owner);
    let over = point(px(10.), px(10.));
    cx.simulate_mouse_move(over, None, Modifiers::none());
    cx.simulate_click(over, Modifiers::none());
    cx.simulate_mouse_move(point(px(12.), px(12.)), None, Modifiers::none());
    assert!(
        !tip_shown(cx),
        "a tooltip pending when its owner was pressed stays down while the pointer rests on it"
    );
    cx.simulate_mouse_move(point(px(300.), px(300.)), None, Modifiers::none());
    cx.simulate_mouse_move(over, None, Modifiers::none());
    assert!(
        tip_shown(cx),
        "hovering again after leaving shows the tooltip"
    );
}

#[gpui::test]
fn a_press_hides_a_shown_tooltip_until_the_pointer_leaves(cx: &mut TestAppContext) {
    let (_, cx) = cx.add_window_view(|_, _| Owner);
    let over = point(px(10.), px(10.));
    cx.simulate_mouse_move(over, None, Modifiers::none());
    assert!(tip_shown(cx), "hovering shows the tooltip");
    cx.simulate_click(over, Modifiers::none());
    cx.simulate_mouse_move(point(px(12.), px(12.)), None, Modifiers::none());
    assert!(
        !tip_shown(cx),
        "the press hides it and moving over the owner keeps it hidden"
    );
}

struct ClickOwner(Rc<Cell<usize>>);

impl Render for ClickOwner {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let clicks = self.0.clone();
        div().size(px(400.)).child(
            div()
                .id("click-owner")
                .size(px(100.))
                .on_click(move |_, _, _| clicks.set(clicks.get() + 1))
                .tooltip(|_, cx| cx.new(|_| Tip).into()),
        )
    }
}

#[gpui::test]
fn moving_during_a_click_keeps_the_tooltip_down_until_the_pointer_leaves(cx: &mut TestAppContext) {
    let clicks = Rc::new(Cell::new(0));
    let (_, cx) = cx.add_window_view(|_, _| ClickOwner(clicks.clone()));
    let over = point(px(10.), px(10.));
    let moved = point(px(12.), px(10.));
    cx.simulate_mouse_move(over, None, Modifiers::none());
    cx.simulate_mouse_down(over, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(moved, Some(MouseButton::Left), Modifiers::none());
    cx.simulate_mouse_up(moved, MouseButton::Left, Modifiers::none());
    assert_eq!(clicks.get(), 1, "the clickable owner handles the click");
    cx.simulate_mouse_move(point(px(13.), px(10.)), None, Modifiers::none());
    assert!(
        !tip_shown(cx),
        "pointer jitter during a click must not rearm the tooltip"
    );
    cx.simulate_mouse_move(point(px(300.), px(300.)), None, Modifiers::none());
    cx.simulate_mouse_move(over, None, Modifiers::none());
    assert!(tip_shown(cx), "leaving and returning rearms the tooltip");
}
