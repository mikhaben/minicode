use super::*;
use crate::settings::flow_tests::{Fixture, until};
use crate::settings::view::control_tests::{click, press};
use gpui::TestAppContext;

#[gpui::test]
fn a_reset_confirmation_keeps_the_identity_it_opened_with(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::field::bind_keys);
    cx.update(minicode_ui::locator::start_locating);
    let (page, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        AccountsPage::new(fixture.machine.clone(), AccountProvider::Codex, cx)
    });
    cx.simulate_resize(gpui::size(gpui::px(960.), gpui::px(900.)));
    cx.simulate_a11y_activation();
    until(cx, "the Codex login's reset is offered", |cx| {
        page.read(cx)
            .view()
            .logins
            .iter()
            .any(|login| login.id == "codex-demo" && !login.resets.is_empty())
    });
    let opened = page.read_with(cx, |page, cx| {
        test_support::usage(page, cx)
            .values()
            .find_map(|report| report.identity_key.clone())
            .expect("the demo login's usage names its identity")
    });
    press(cx, "account-actions-codex-demo");
    click(cx, "Use reset");
    page.update(cx, |page, cx| {
        test_support::edit_store(page, cx, |store| {
            for report in store.usage.values_mut() {
                report.identity_key = Some("another-login-at-that-folder".into());
            }
        })
    });
    press(cx, "account-confirm");
    until(cx, "the reset reaches the machine", |_| {
        !fixture.calls("usage.codex.consumeResetCredit").is_empty()
    });
    assert_eq!(
        fixture.calls("usage.codex.consumeResetCredit")[0]["params"]["expectedIdentityKey"],
        opened.as_str()
    );
}

#[gpui::test]
fn replacing_an_api_key_names_it_an_api_key(cx: &mut TestAppContext) {
    let fixture = crate::settings::flow_tests::offline(cx);
    let (page, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let mut page = AccountsPage::new(fixture.machine.clone(), AccountProvider::Opencode, cx);
        page.dialog_only = true;
        page
    });
    cx.simulate_a11y_activation();
    page.update(cx, |page, cx| {
        page.open_dialog(
            Dialog::Secret {
                provider: AccountProvider::Opencode,
                account: Some("opencode-key".into()),
            },
            cx,
        )
    });
    minicode_launch::testing::render_frame(cx);
    let controls = cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("accessibility reader")
            .controls()
    });
    assert!(
        controls.contains(&minicode_ui::a11y::Control::new(
            "Dialog",
            "Replace API key"
        )),
        "{controls:?}"
    );
}
