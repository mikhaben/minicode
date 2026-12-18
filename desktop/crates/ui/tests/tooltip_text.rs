use std::time::Duration;

use gpui::{
    AnyElement, Bounds, Context, InteractiveElement, IntoElement, Modifiers, ParentElement, Pixels,
    Render, StatefulInteractiveElement, Styled, TestAppContext, VisualTestContext, Window, div,
    point, px,
};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::tooltip::tooltip;
use minicode_ui::{HugeIcon, IconButton};

const SHORT: &str = "Stop";
const LONG: &str = "Stop the running turn and send this message next, after the agent has finished writing what it was in the middle of";
const WIDEST_TOOLTIP: Pixels = px(320.);

struct Owner(fn() -> AnyElement);

impl Render for Owner {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size(px(900.)).child((self.0)())
    }
}

fn hover(owner: fn() -> AnyElement, cx: &mut TestAppContext) -> &mut VisualTestContext {
    cx.update(|cx| cx.set_global(derive_theme(&DEFAULT_APPEARANCE)));
    let (_, cx) = cx.add_window_view(move |_, _| Owner(owner));
    cx.simulate_mouse_move(point(px(10.), px(10.)), None, Modifiers::none());
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx
}

fn tooltip_bounds(text: &str, cx: &mut VisualTestContext) -> Option<Bounds<Pixels>> {
    cx.debug_bounds(format!("tooltip {text}").leak())
}

fn short_owner() -> AnyElement {
    div()
        .id("owner")
        .size(px(100.))
        .tooltip(tooltip(SHORT))
        .into_any_element()
}

fn long_owner() -> AnyElement {
    div()
        .id("owner")
        .size(px(100.))
        .tooltip(tooltip(LONG))
        .into_any_element()
}

fn row_with_a_disabled_icon_button() -> AnyElement {
    div()
        .id("row")
        .size(px(100.))
        .tooltip(tooltip("Row"))
        .child(IconButton::new("edit", HugeIcon::Pencil, px(14.), "Edit").disabled(true))
        .into_any_element()
}

#[gpui::test]
fn a_long_tooltip_wraps_at_the_widest_tooltip_width(cx: &mut TestAppContext) {
    let short = tooltip_bounds(SHORT, hover(short_owner, cx)).expect("the short tooltip shows");
    let long = tooltip_bounds(LONG, hover(long_owner, cx)).expect("the long tooltip shows");
    assert!(
        long.size.width <= WIDEST_TOOLTIP,
        "a long tooltip grew to {:?}, wider than {WIDEST_TOOLTIP:?}",
        long.size.width
    );
    assert!(
        long.size.height > short.size.height,
        "a long tooltip stayed one line high: {:?} vs {:?}",
        long.size.height,
        short.size.height
    );
    assert!(
        short.size.width < px(80.),
        "a short tooltip widened to {:?}",
        short.size.width
    );
}

#[gpui::test]
fn a_disabled_icon_button_names_itself_instead_of_showing_its_row(cx: &mut TestAppContext) {
    let cx = hover(row_with_a_disabled_icon_button, cx);
    assert!(
        tooltip_bounds("Row", cx).is_none(),
        "the row's tooltip showed over its disabled button"
    );
    assert!(
        tooltip_bounds("Edit", cx).is_some(),
        "the disabled button's label did not show"
    );
}
