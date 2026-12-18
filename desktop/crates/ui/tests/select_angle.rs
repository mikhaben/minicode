#![cfg(target_os = "macos")]

use std::sync::Arc;

use gpui::{
    AppContext, Context, HeadlessAppContext, IntoElement, Modifiers, MouseButton, MouseDownEvent,
    MouseUpEvent, ParentElement, PlatformInput, Render, Styled, Window, div, point, px, size,
};
use gpui_apple::{AppleTextSystem, metal_renderer::MetalHeadlessRenderer};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::{
    controls::{Select, SelectLook},
    icon::IconAssets,
};

struct Picker;

impl Render for Picker {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        let mut look = SelectLook::minicode(&theme);
        look.height = Some(px(32.));
        div()
            .size_full()
            .p(px(16.))
            .bg(theme.bg)
            .child(Select::new("angle", "Angle", vec![(0, "".into())], 0, look).width(px(200.)))
    }
}

#[test]
fn an_open_select_paints_its_chevron_as_a_half_turn_of_the_closed_chevron() {
    let mut cx = HeadlessAppContext::with_platform(
        Arc::new(AppleTextSystem::new()),
        Arc::new(IconAssets),
        || Ok(Some(Box::new(MetalHeadlessRenderer::new()))),
    );
    cx.allow_parking();
    cx.update(|cx| {
        cx.set_reduce_motion(true);
        cx.set_global(derive_theme(&DEFAULT_APPEARANCE));
    });
    let window = cx
        .open_window(size(px(240.), px(160.)), |_, cx| cx.new(|_| Picker))
        .expect("headless picker")
        .into();
    let frame = |cx: &mut HeadlessAppContext| {
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
        })
        .expect("draw picker");
        cx.run_until_parked();
    };
    frame(&mut cx);
    let scale = cx
        .update_window(window, |_, window, _| window.scale_factor())
        .expect("picker scale");
    let closed = cx.capture_screenshot(window).expect("closed picker image");
    cx.update_window(window, |_, window, cx| {
        let at = point(px(80.), px(32.));
        window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                position: at,
                button: MouseButton::Left,
                modifiers: Modifiers::none(),
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
        window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                position: at,
                button: MouseButton::Left,
                modifiers: Modifiers::none(),
                click_count: 1,
            }),
            cx,
        );
    })
    .expect("open picker");
    frame(&mut cx);
    cx.advance_clock(minicode_ui::transition::TAILWIND.duration);
    frame(&mut cx);
    let open = cx.capture_screenshot(window).expect("open picker image");
    let left = (193. * scale) as u32;
    let top = (25. * scale) as u32;
    let side = (14. * scale) as u32;
    let mut changed = 0;
    for y in 0..side {
        for x in 0..side {
            let before = closed.get_pixel(left + x, top + y);
            let after = open.get_pixel(left + x, top + y);
            changed += usize::from(before != after);
            let rotated = closed.get_pixel(left + side - x - 1, top + side - y - 1);
            assert!(
                rotated
                    .0
                    .iter()
                    .zip(after.0)
                    .all(|(a, b)| a.abs_diff(b) <= 1),
                "the open chevron is not rotated at {x},{y}: {rotated:?} != {after:?}"
            );
        }
    }
    assert!(
        changed > 0,
        "opening the Select must change the chevron direction"
    );
}
