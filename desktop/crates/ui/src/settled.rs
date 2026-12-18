use gpui::{Bounds, Modifiers, Pixels, VisualTestContext};

const SETTLE_FRAMES: usize = 20;

fn drawn(cx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
        crate::locator::fresh_frame(window, cx);
    });
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not drawn"))
}

pub fn bounds(cx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    let mut last = drawn(cx, selector);
    for _ in 1..SETTLE_FRAMES {
        let next = drawn(cx, selector);
        if next == last {
            return next;
        }
        last = next;
    }
    panic!(
        "{selector} still moved at the {SETTLE_FRAMES}-frame limit (last at {last:?}). Seed the data the layout waits on before clicking"
    )
}

pub fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let at = bounds(cx, selector).center();
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
}
