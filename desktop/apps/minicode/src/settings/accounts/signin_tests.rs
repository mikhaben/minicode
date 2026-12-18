use gpui::TestAppContext;
use minicode_connection::minicode_protocol::accounts::{AccountProvider, SignInProgress};
use serde_json::json;

use super::AccountsPage;
use crate::settings::flow_tests::{Fixture, until};
use crate::settings::view::control_tests::click;
use minicode_app_client::accounts::Dialog;

fn progress(state: &str) -> SignInProgress {
    serde_json::from_value(json!({
        "signinId": "synthetic-signin",
        "provider": "claude",
        "flow": "code",
        "state": state,
        "error": "The browser closed",
    }))
    .expect("a synthetic sign-in")
}

fn receive(
    page: &mut AccountsPage,
    progress: SignInProgress,
    cx: &mut gpui::Context<AccountsPage>,
) {
    page.session.update(cx, |session, cx| {
        session.receive_sign_in(AccountProvider::Claude, Some(progress));
        cx.notify();
    });
}

fn mount(
    cx: &mut TestAppContext,
) -> (
    Fixture,
    gpui::Entity<AccountsPage>,
    &mut gpui::VisualTestContext,
) {
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::locator::start_locating);
    let (page, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        AccountsPage::new(fixture.machine.clone(), AccountProvider::Claude, cx)
    });
    cx.simulate_a11y_activation();
    until(cx, "the accounts snapshot arrives", |cx| {
        page.read(cx).f.snapshot.is_some() && !page.read(cx).busy()
    });
    (fixture, page, cx)
}

fn shown(cx: &mut gpui::VisualTestContext, id: &str) -> bool {
    minicode_launch::testing::render_frame(cx);
    minicode_launch::testing::locate(cx, &minicode_ui::locator::Find::Id(id.into()), None).is_some()
}

#[gpui::test]
fn a_rejected_pasted_callback_renders_its_failure(cx: &mut TestAppContext) {
    let (_fixture, page, cx) = mount(cx);
    page.update(cx, |page, cx| {
        let mut failed = progress("failed");
        failed.flow = minicode_connection::minicode_protocol::accounts::SignInFlow::Loopback;
        failed.reason = Some("code_rejected".into());
        failed.error = Some("The provider rejected this authorization code".into());
        receive(page, failed.clone(), cx);
        page.open_dialog(Dialog::SignIn(failed), cx);
    });
    minicode_launch::testing::render_frame(cx);
    assert!(cx.debug_bounds("signin-error").is_some());
    assert!(shown(cx, "restart-signin"));
}

#[gpui::test]
fn closing_a_running_signin_dialog_cancels_the_daemon_signin(cx: &mut TestAppContext) {
    let (fixture, page, cx) = mount(cx);
    page.update(cx, |page, cx| {
        receive(page, progress("waiting"), cx);
        page.open_dialog(Dialog::SignIn(progress("waiting")), cx);
    });
    click(cx, "Close");
    until(cx, "the close cancels the sign-in", |_| {
        !fixture.calls("accounts.signin.cancel").is_empty()
    });
    assert_eq!(
        fixture.calls("accounts.signin.cancel")[0]["params"]["signinId"],
        "synthetic-signin"
    );
    assert!(page.read_with(cx, |page, _| page.dialog().is_none()));
}

#[gpui::test]
fn a_failed_signin_offers_try_again_which_starts_a_new_signin(cx: &mut TestAppContext) {
    let (fixture, page, cx) = mount(cx);
    page.update(cx, |page, cx| {
        receive(page, progress("failed"), cx);
    });
    assert!(shown(cx, "dismiss-failed-signin"));
    click(cx, "Try again");
    until(cx, "Try again starts a sign-in", |_| {
        !fixture.calls("accounts.signin.start").is_empty()
    });
    assert_eq!(
        fixture.calls("accounts.signin.start")[0]["params"]["provider"],
        "claude"
    );
}

#[gpui::test]
fn a_finishing_signin_tile_offers_no_cancel(cx: &mut TestAppContext) {
    let (_fixture, page, cx) = mount(cx);
    page.update(cx, |page, cx| {
        receive(page, progress("waiting"), cx);
    });
    assert!(
        shown(cx, "cancel-signin"),
        "a waiting sign-in can be cancelled"
    );
    page.update(cx, |page, cx| {
        receive(page, progress("exchanging"), cx);
    });
    assert!(!shown(cx, "cancel-signin"), "a finishing sign-in lands");
    assert!(cx.debug_bounds("signin-pending").is_some());
}

#[gpui::test]
fn an_expired_browser_signin_stays_visible_and_can_retry_by_code(cx: &mut TestAppContext) {
    let (fixture, page, cx) = mount(cx);
    page.update(cx, |page, cx| {
        let mut expired = progress("expired");
        expired.flow = minicode_connection::minicode_protocol::accounts::SignInFlow::Loopback;
        expired.account_id = Some("parked".into());
        expired.reason = Some("timeout".into());
        receive(page, expired, cx);
    });
    assert!(shown(cx, "dismiss-failed-signin"));
    assert!(!shown(cx, "signin-pending"));
    click(cx, "Sign in with code");
    until(cx, "manual code sign-in requested", |_| {
        !fixture.calls("accounts.signin.start").is_empty()
    });
    let calls = fixture.calls("accounts.signin.start");
    assert_eq!(calls[0]["params"]["flow"], "code");
    assert_eq!(calls[0]["params"]["accountId"], "parked");
}

#[gpui::test]
fn retry_keeps_the_failed_signins_flow_and_account(cx: &mut TestAppContext) {
    let (fixture, page, cx) = mount(cx);
    page.update(cx, |page, cx| {
        let mut failed = progress("failed");
        failed.account_id = Some("parked".into());
        receive(page, failed, cx);
    });
    click(cx, "Try again");
    until(cx, "code flow retried for the same account", |_| {
        !fixture.calls("accounts.signin.start").is_empty()
    });
    let calls = fixture.calls("accounts.signin.start");
    assert_eq!(calls[0]["params"]["flow"], "code");
    assert_eq!(calls[0]["params"]["accountId"], "parked");
}

#[gpui::test]
fn a_local_claude_login_can_start_without_a_browser_callback(cx: &mut TestAppContext) {
    let (fixture, _page, cx) = mount(cx);
    click(cx, "Add login");
    click(cx, "Sign in with code");
    until(cx, "manual code flow starts", |_| {
        !fixture.calls("accounts.signin.start").is_empty()
    });
    assert_eq!(
        fixture.calls("accounts.signin.start")[0]["params"]["flow"],
        "code"
    );
}

#[gpui::test]
fn a_waiting_browser_signin_can_submit_the_failed_callback_url(cx: &mut TestAppContext) {
    let (fixture, page, cx) = mount(cx);
    let callback = "https://localhost:49152/callback?code=synthetic&state=synthetic";
    page.update(cx, |page, cx| {
        let mut waiting = progress("waiting");
        waiting.flow = minicode_connection::minicode_protocol::accounts::SignInFlow::Loopback;
        waiting.url = Some("https://example.invalid/authorize".into());
        receive(page, waiting.clone(), cx);
        page.open_dialog(Dialog::SignIn(waiting), cx);
        page.secret
            .update(cx, |field, cx| field.set_text(callback, cx));
    });
    assert!(shown(cx, "copy-signin-link"));
    click(cx, "Continue");
    until(
        cx,
        "the pasted callback is submitted to the same attempt",
        |_| !fixture.calls("accounts.signin.code").is_empty(),
    );
    let calls = fixture.calls("accounts.signin.code");
    assert_eq!(calls[0]["params"]["signinId"], "synthetic-signin");
    assert_eq!(calls[0]["params"]["code"], callback);
}

fn landed(error: Option<&str>) -> SignInProgress {
    let mut landed = progress("succeeded");
    landed.account_id = Some("landed".into());
    landed.reason = error.map(|_| "account_in_use".into());
    landed.error = error.map(str::to_owned);
    landed
}

#[gpui::test]
fn a_signin_saved_but_not_activated_says_why_without_failure_actions(cx: &mut TestAppContext) {
    let (_fixture, page, cx) = mount(cx);
    let refusal = "1 running session uses this account; stop it first";
    page.update(cx, |page, cx| {
        receive(page, progress("waiting"), cx);
        page.open_dialog(Dialog::SignIn(progress("waiting")), cx);
        receive(page, landed(Some(refusal)), cx);
    });
    minicode_launch::testing::render_frame(cx);
    page.read_with(cx, |page, _| {
        assert!(page.dialog().is_none());
        assert_eq!(page.f.flow.fresh_login.as_deref(), Some("landed"));
        assert_eq!(
            page.f
                .flow
                .not_activated
                .as_ref()
                .map(|(_, notice)| notice.as_str()),
            Some(format!("Signed in, but not activated: {refusal}").as_str())
        );
        assert!(page.error().is_none());
    });
    assert!(cx.debug_bounds("signin-not-activated").is_some());
    assert!(!shown(cx, "retry-account-read"));
    assert!(!shown(cx, "dismiss-failed-signin"));
    assert!(cx.debug_bounds("signin-pending").is_none());
}

#[gpui::test]
fn an_activated_signin_shows_no_not_activated_line(cx: &mut TestAppContext) {
    let (_fixture, page, cx) = mount(cx);
    page.update(cx, |page, cx| {
        receive(page, progress("waiting"), cx);
        page.open_dialog(Dialog::SignIn(progress("waiting")), cx);
        receive(page, landed(None), cx);
    });
    minicode_launch::testing::render_frame(cx);
    assert!(page.read_with(cx, |page, _| page.f.flow.not_activated.is_none()));
    assert!(cx.debug_bounds("signin-not-activated").is_none());
}
