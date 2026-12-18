use super::*;
use crate::settings::flow_tests::{Fixture, until};
use crate::settings::view::control_tests::{click, press_debug};
use gpui::{TestAppContext, size};

#[gpui::test]
fn pair_address_controls_choose_the_address_mint_a_code_and_dismiss(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::field::bind_keys);
    let (dialog, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let mut dialog = PairDevice::new(fixture.machine.clone(), cx);
        dialog.capture_fixture("pair-address", cx);
        dialog
    });
    cx.simulate_resize(size(px(1440.), px(900.)));
    cx.simulate_a11y_activation();
    press_debug(cx, "pair-via-custom");
    assert!(!dialog.read_with(cx, |dialog, _| dialog.tailscale));
    click(cx, "HTTPS address");
    cx.simulate_input("https://synthetic.invalid");
    press_debug(cx, "pair-via-tailscale");
    assert!(dialog.read_with(cx, |dialog, _| dialog.tailscale));
    let closed = std::rc::Rc::new(std::cell::Cell::new(0));
    let observed = closed.clone();
    let _events = cx.update(|_, cx| {
        cx.subscribe(&dialog, move |_, _: &Closed, _| {
            observed.set(observed.get() + 1)
        })
    });
    click(cx, "Cancel");
    click(cx, "Close");
    assert_eq!(closed.get(), 2);
    click(cx, "Show code");
    until(cx, "pairing code requested", |_| {
        !fixture.calls("auth.pairing.create").is_empty()
    });
    until(cx, "pairing code returned", |cx| {
        dialog.read(cx).code.is_some()
    });
    assert!(dialog.read_with(cx, |dialog, _| dialog.error.is_none()));
}

#[gpui::test]
fn pairing_code_has_a_selectable_link_back_and_only_expired_codes_offer_new_code(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    let (dialog, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let mut dialog = PairDevice::new(fixture.machine.clone(), cx);
        dialog.capture_fixture("pair-code", cx);
        dialog
    });
    cx.simulate_a11y_activation();
    minicode_launch::testing::render_frame(cx);
    assert!(cx.debug_bounds("copy-pair-code").is_none());
    assert!(cx.debug_bounds("new-pairing-code").is_none());
    assert!(cx.debug_bounds("pairing-selectable-link").is_some());
    click(cx, "Back");
    assert!(dialog.read_with(cx, |dialog, _| dialog.code.is_none()));
    dialog.update(cx, |dialog, cx| {
        dialog.capture_fixture("pair-code", cx);
        dialog.expired = true;
        cx.notify();
    });
    click(cx, "New code");
    until(cx, "replacement pairing requested", |_| {
        !fixture.calls("auth.pairing.create").is_empty()
    });
}
