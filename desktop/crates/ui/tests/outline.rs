use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    Context, FocusHandle, Hsla, InteractiveElement, IntoElement, KeyUpEvent, Keystroke, Modifiers,
    ParentElement, Render, StatefulInteractiveElement, Styled, TestAppContext, VisualTestContext,
    Window, div, px,
};
use minicode_ui::focus::Reachable;

const WIDTH: f32 = 2.5;
const OFFSET: f32 = 2.;
const RADIUS: f32 = 6.;
const SIDE: f32 = 40.;

fn accent() -> Hsla {
    minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE).accent
}

struct Pair {
    root: FocusHandle,
    _undrawn: FocusHandle,
    clicks: Rc<Cell<u32>>,
}

#[derive(Clone, Copy)]
enum Start {
    Root,
    Nowhere,
    Undrawn,
}

impl Render for Pair {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let pressable = |id: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .reachable(gpui::Outline {
                    width: px(WIDTH),
                    offset: px(OFFSET),
                    color: accent(),
                })
                .size(px(SIDE))
                .rounded(px(RADIUS))
        };
        let clicks = self.clicks.clone();
        div()
            .track_focus(&self.root)
            .on_key_down(minicode_ui::focus::traverse)
            .flex()
            .gap(px(20.))
            .p(px(20.))
            .child(pressable("first").on_click(move |_, _, _| clicks.set(clicks.get() + 1)))
            .child(pressable("second"))
    }
}

fn open(cx: &mut TestAppContext) -> (Rc<Cell<u32>>, FocusHandle, &mut VisualTestContext) {
    open_with(Start::Root, cx)
}

fn open_with(
    start: Start,
    cx: &mut TestAppContext,
) -> (Rc<Cell<u32>>, FocusHandle, &mut VisualTestContext) {
    let clicks = Rc::new(Cell::new(0));
    let counted = clicks.clone();
    let (view, cx) = cx.add_window_view(move |window, cx| {
        let root = cx.focus_handle();
        let undrawn = cx.focus_handle();
        match start {
            Start::Root => window.focus(&root, cx),
            Start::Undrawn => window.focus(&undrawn, cx),
            Start::Nowhere => {}
        }
        Pair {
            root,
            _undrawn: undrawn,
            clicks: counted,
        }
    });
    cx.run_until_parked();
    let root = cx.update(|_, cx| view.read(cx).root.clone());
    (clicks, root, cx)
}

fn outlines(cx: &mut VisualTestContext) -> Vec<gpui::Quad> {
    cx.update(|window, _| {
        window
            .painted_quads()
            .into_iter()
            .filter(|quad| quad.border_color == accent() && quad.border_widths.top.0 > 0.)
            .fold(Vec::new(), |mut outlines: Vec<gpui::Quad>, quad| {
                if !outlines.iter().any(|seen| seen.bounds == quad.bounds) {
                    outlines.push(quad);
                }
                outlines
            })
    })
}

fn redraw(cx: &mut VisualTestContext) {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
}

#[gpui::test]
fn keyboard_focus_draws_the_outline_outside_the_box_without_moving_it(cx: &mut TestAppContext) {
    let (_, _, cx) = open(cx);
    let resting = cx.debug_bounds("first").expect("the first pressable");
    assert!(outlines(cx).is_empty(), "nothing is focused yet");
    cx.simulate_keystrokes("tab");
    redraw(cx);
    let painted = outlines(cx);
    assert_eq!(painted.len(), 1, "one outline, on the focused pressable");
    let scale = cx.update(|window, _| window.scale_factor());
    let grow = px(OFFSET + WIDTH).scale(scale);
    let box_bounds = resting.scale(scale);
    let outline = &painted[0];
    assert_eq!(outline.bounds.origin.x, box_bounds.origin.x - grow);
    assert_eq!(outline.bounds.origin.y, box_bounds.origin.y - grow);
    assert_eq!(outline.bounds.size.width, box_bounds.size.width + grow * 2.);
    assert_eq!(outline.border_widths.top, px(WIDTH).scale(scale));
    assert_eq!(
        outline.corner_radii.top_left,
        px(RADIUS).scale(scale) + grow
    );
    assert_eq!(
        cx.debug_bounds("first"),
        Some(resting),
        "an outline takes no layout space"
    );
    cx.simulate_keystrokes("tab");
    redraw(cx);
    let moved = outlines(cx);
    assert_eq!(moved.len(), 1);
    let second = cx
        .debug_bounds("second")
        .expect("the second pressable")
        .scale(scale);
    assert_eq!(moved[0].bounds.origin.x, second.origin.x - grow);
}

#[gpui::test]
fn a_mouse_click_keeps_focus_where_it_was_and_tab_still_reaches_the_pressable(
    cx: &mut TestAppContext,
) {
    let (clicks, root, cx) = open(cx);
    let first = cx.debug_bounds("first").expect("the first pressable");
    cx.simulate_click(first.center(), Modifiers::none());
    redraw(cx);
    assert_eq!(clicks.get(), 1);
    assert!(
        cx.update(|window, _| root.is_focused(window)),
        "a mouse press leaves focus where it was, as WebKit does for a button"
    );
    assert!(outlines(cx).is_empty(), "no outline after a mouse press");
    cx.simulate_keystrokes("tab");
    redraw(cx);
    assert_eq!(outlines(cx).len(), 1, "Tab still reaches the pressable");
    let enter = Keystroke::parse("enter").expect("enter parses");
    cx.simulate_keystrokes("enter");
    cx.simulate_event(KeyUpEvent { keystroke: enter });
    cx.run_until_parked();
    assert_eq!(
        clicks.get(),
        2,
        "Enter clicks the keyboard-focused pressable"
    );
}

fn a_press_with_focus_off_screen_starts_tab_after_the_pressed_pressable(
    start: Start,
    cx: &mut TestAppContext,
) {
    let (clicks, _, cx) = open_with(start, cx);
    let first = cx.debug_bounds("first").expect("the first pressable");
    cx.simulate_click(first.center(), Modifiers::none());
    redraw(cx);
    assert_eq!(clicks.get(), 1);
    assert!(outlines(cx).is_empty(), "no outline after a mouse press");
    cx.simulate_keystrokes("tab");
    redraw(cx);
    let painted = outlines(cx);
    assert_eq!(painted.len(), 1, "Tab moves on from the pressed pressable");
    let scale = cx.update(|window, _| window.scale_factor());
    let second = cx
        .debug_bounds("second")
        .expect("the second pressable")
        .scale(scale);
    assert!(
        painted[0].bounds.origin.x < second.origin.x,
        "the outline is on the second pressable"
    );
    assert!(painted[0].bounds.origin.x + painted[0].bounds.size.width > second.origin.x);
}

#[gpui::test]
fn with_focus_nowhere_a_mouse_press_starts_tab_after_the_pressed_pressable(
    cx: &mut TestAppContext,
) {
    a_press_with_focus_off_screen_starts_tab_after_the_pressed_pressable(Start::Nowhere, cx);
}

#[gpui::test]
fn with_focus_on_an_undrawn_element_a_mouse_press_starts_tab_after_the_pressed_pressable(
    cx: &mut TestAppContext,
) {
    a_press_with_focus_off_screen_starts_tab_after_the_pressed_pressable(Start::Undrawn, cx);
}
