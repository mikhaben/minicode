use super::*;
use crate::settings::flow_tests::{Fixture, until};
use crate::settings::view::control_tests::{click, press};
use gpui::{App, Entity, TestAppContext, VisualTestContext, px, size};
use minicode_launch::testing::render_frame;
use minicode_ui::locator::{Find, Target};
use serde_json::json;

fn shown(cx: &mut VisualTestContext, id: &str) -> bool {
    minicode_launch::testing::locate(cx, &Find::Id(id.into()), Some(Target::Press)).is_some()
}

fn labelled(cx: &mut VisualTestContext, label: &str) -> bool {
    minicode_launch::testing::locate(cx, &Find::Label(label.into()), None).is_some()
}

fn sign_ins_read(page: &Entity<AccountsPage>, cx: &App) -> bool {
    page.read(cx)
        .session
        .read(cx)
        .store()
        .sign_ins_read
        .contains(&AccountProvider::Antigravity)
}

fn mount<'a>(
    fixture: &Fixture,
    cx: &'a mut TestAppContext,
) -> (Entity<AccountsPage>, &'a mut VisualTestContext) {
    let remote = cx
        .update(|cx| fixture.machine.bridged("mock-remote", cx))
        .expect("an SSH machine");
    cx.update(minicode_ui::locator::start_locating);
    let (overview, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        AccountsOverview::new(remote, cx)
    });
    cx.simulate_resize(size(px(1100.), px(1700.)));
    cx.simulate_a11y_activation();
    let page = overview.read_with(cx, |overview, _| {
        overview.pages.last().expect("the Google page").clone()
    });
    until(cx, "the Google pool snapshot arrives", |cx| {
        page.read(cx).f.online && page.read(cx).f.snapshot.is_some() && sign_ins_read(&page, cx)
    });
    (page, cx)
}

fn open_add_menu(page: &Entity<AccountsPage>, cx: &mut VisualTestContext) {
    page.update(cx, |page, cx| {
        page.add_menu = true;
        cx.notify();
    });
    render_frame(cx);
}

#[gpui::test]
fn the_google_section_renders_standard_oauth_cards(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (page, cx) = mount(&fixture, cx);
    until(cx, "the Google pool login and its usage arrive", |cx| {
        page.read(cx).view().logins.iter().any(|login| {
            matches!(
                &login.usage,
                minicode_app_client::rules::accounts::LoginUsage::Windows { windows, .. }
                    if !windows.is_empty()
            )
        })
    });
    render_frame(cx);
    assert!(!shown(cx, "account-actions-antigravity"));
    let logins = page.read_with(cx, |page, _| page.view().logins);
    assert!(!logins.is_empty());
    let google = &logins[0];
    let identity = google.identity.as_ref().expect("Google identity");
    assert!(identity.name.is_some());
    assert!(identity.email.is_some());
    let labels = match &google.usage {
        minicode_app_client::rules::accounts::LoginUsage::Windows { windows, .. } => windows
            .iter()
            .map(|window| window.label.as_str())
            .collect::<Vec<_>>(),
        other => panic!("expected Google usage windows, got {other:?}"),
    };
    assert_eq!(labels, vec!["5-hour", "Weekly"]);

    open_add_menu(&page, cx);
    assert!(labelled(cx, "Browser login"));
    assert!(labelled(cx, "API key"));
    assert!(!labelled(cx, "Sign in with code"));
    assert!(!labelled(cx, "Use machine login"));
    assert!(!labelled(cx, "Check machine login"));
}

#[gpui::test]
fn a_local_google_add_menu_offers_loopback_code_and_api_key(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::locator::start_locating);
    let local = fixture.machine.clone();
    let (overview, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        AccountsOverview::new(local, cx)
    });
    cx.simulate_resize(size(px(1100.), px(1700.)));
    cx.simulate_a11y_activation();
    let page = overview.read_with(cx, |overview, _| {
        overview.pages.last().expect("the Google page").clone()
    });
    until(cx, "the local Google pool snapshot arrives", |cx| {
        page.read(cx).f.online && page.read(cx).f.snapshot.is_some() && sign_ins_read(&page, cx)
    });
    open_add_menu(&page, cx);
    assert!(labelled(cx, "Browser login"));
    assert!(labelled(cx, "Sign in with code"));
    assert!(labelled(cx, "API key"));
    click(cx, "Browser login");
    until(cx, "the local Google loopback sign-in starts", |_| {
        !fixture.calls("accounts.signin.start").is_empty()
    });
    let start = &fixture.calls("accounts.signin.start")[0];
    assert_eq!(start["params"]["provider"], "antigravity");
    assert_eq!(start["params"]["flow"], "loopback");
}

#[gpui::test]
fn a_google_sign_in_on_another_client_clears_the_refused_start(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (page, cx) = mount(&fixture, cx);
    let before = page.read_with(cx, |page, _| page.view().logins.len());
    fixture.faults().send(json!({
        "action": "fail", "method": "accounts.signin.start", "env": "mock-remote",
        "match": {"provider": "antigravity", "flow": "code"},
        "error": {"code": "unavailable", "message": "Synthetic start refused", "retryable": false, "uncertain": false},
    }));
    open_add_menu(&page, cx);
    click(cx, "Browser login");
    until(cx, "the refused start is visible", |cx| {
        page.read(cx).error().as_deref() == Some("Synthetic start refused")
    });
    let remote = page.read_with(cx, |page, _| page.machine.clone());
    let start = cx.update(|_, cx| {
        remote.request::<AccountsSignInStart>(
            AccountsSignInStartParams {
                provider: AccountProvider::Antigravity,
                flow: SignInFlow::Code,
                account_id: None,
            },
            cx,
        )
    });
    until(cx, "the remote daemon publishes a code challenge", |cx| {
        page.read(cx)
            .sign_in_progress()
            .is_some_and(|progress| progress.url.is_some())
    });
    let signin_id = page.read_with(cx, |page, _| {
        page.sign_in_progress()
            .expect("the remote code challenge")
            .signin_id
            .clone()
    });
    let finish = cx.update(|_, cx| {
        remote.request::<AccountsSignInCode>(
            AccountsSignInCodeParams {
                signin_id,
                code: "4/0synthetic-code".into(),
            },
            cx,
        )
    });
    until(cx, "the other client's account appears", |cx| {
        let account = page.read(cx);
        account.sign_in_succeeded() && account.view().logins.len() > before
    });
    assert!(page.read_with(cx, |page, _| page.error().is_none()));
    drop((start, finish));
}

#[gpui::test]
fn a_google_code_signin_outlives_settings_and_stays_on_its_own_machine(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (page, cx) = mount(&fixture, cx);
    page.update(cx, |page, cx| page.signin(SignInFlow::Code, None, cx));
    until(cx, "the Google sign-in waits for its code", |cx| {
        page.read(cx).sign_in_progress().is_some_and(|progress| {
            progress.provider == AccountProvider::Antigravity
                && progress.state == SignInState::Waiting
                && progress.url.is_some()
        })
    });
    let signin_id = page.read_with(cx, |page, _| {
        page.sign_in_progress()
            .expect("the original code challenge")
            .signin_id
            .clone()
    });
    let starts = fixture.calls("accounts.signin.start");
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0]["env"], "mock-remote");
    assert_eq!(starts[0]["params"]["flow"], "code");

    let (local, remote) = (
        fixture.machine.clone(),
        page.read_with(cx, |page, _| page.machine.clone()),
    );
    let original = page.downgrade();
    drop(page);
    let google_page = |overview: &Entity<AccountsOverview>, cx: &mut VisualTestContext| {
        overview.read_with(cx, |overview, _| {
            overview.pages.last().expect("the Google page").clone()
        })
    };
    let elsewhere =
        cx.update(|window, cx| window.replace_root(cx, |_, cx| AccountsOverview::new(local, cx)));
    let elsewhere = google_page(&elsewhere, cx);
    until(cx, "the other machine's Google page loads", |cx| {
        elsewhere.read(cx).f.snapshot.is_some() && sign_ins_read(&elsewhere, cx)
    });
    assert!(original.upgrade().is_none());
    assert!(elsewhere.read_with(cx, |page, _| page.sign_in_progress().is_none()));
    render_frame(cx);
    assert!(!shown(cx, "continue-google-signin"));

    let reopened =
        cx.update(|window, cx| window.replace_root(cx, |_, cx| AccountsOverview::new(remote, cx)));
    let reopened = google_page(&reopened, cx);
    until(
        cx,
        "the reopened page shows the running Google sign-in",
        |cx| {
            reopened
                .read(cx)
                .sign_in_progress()
                .is_some_and(|progress| progress.signin_id == signin_id)
        },
    );
    render_frame(cx);
    press(cx, "continue-google-signin");
    render_frame(cx);
    assert!(cx.debug_bounds("signin-code-entry").is_some());
    press(cx, "cancel-signin-dialog");
    until(
        cx,
        "the cancel reaches the machine running the sign-in",
        |_| fixture.calls("accounts.signin.cancel").len() == 1,
    );
    let cancel = &fixture.calls("accounts.signin.cancel")[0];
    assert_eq!(cancel["env"], "mock-remote");
    assert_eq!(cancel["params"]["signinId"], signin_id.as_str());
    assert_eq!(fixture.calls("accounts.signin.start").len(), 1);
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "off-screen Accounts captures; set CLI_CARD_CAPTURE_OUT to a scratch directory"]
fn capture_google_account_states() {
    use crate::settings::remaining::kit_captures::{capture, capture_scenario};

    let out = std::path::PathBuf::from(std::env::var("CLI_CARD_CAPTURE_OUT").expect("output"));
    std::fs::create_dir_all(&out).expect("capture directory");
    {
        let (mut capture, overview, _data, _server, _runtime) =
            capture_scenario("empty", 0., AccountsOverview::new);
        capture
            .until("Empty account snapshots loaded", |cx| {
                overview.read_with(cx, |page, cx| {
                    page.pages.iter().all(|provider| {
                        provider
                            .read(cx)
                            .f
                            .snapshot
                            .as_ref()
                            .is_some_and(|snapshot| snapshot.accounts.is_empty())
                    })
                })
            })
            .expect("the empty machine reports no stored accounts");
        capture.settle("Four empty provider headers");
        capture.save_png(&out.join("accounts-empty-providers.png"));
    }
    let (mut capture, overview, _data, _server, _runtime) = capture(500., AccountsOverview::new);
    let page = overview.read_with(capture.app(), |overview, _| {
        overview.pages.last().expect("the Google page").clone()
    });
    capture
        .until("Google pool login loaded", |cx| {
            page.read_with(cx, |page, _| {
                page.f.snapshot.is_some() && page.f.online && !page.view().logins.is_empty()
            })
        })
        .expect("the Google pool holds its demo login");
    capture.settle("Google standard account card");
    capture.save_png(&out.join("accounts-google-standard.png"));
    page.update(capture.app(), |page, cx| {
        page.add_menu = true;
        cx.notify();
    });
    capture.settle("Google Add login menu");
    capture.save_png(&out.join("accounts-google-add-menu.png"));
    page.update(capture.app(), |page, cx| {
        page.add_menu = false;
        cx.notify();
    });
    let before = page.read_with(capture.app(), |page, _| page.view().logins.len());
    page.update(capture.app(), |page, cx| {
        page.session.update(cx, |session, cx| {
            session.store_token(
                AccountProvider::Antigravity,
                None,
                "AIza-synthetic-key".into(),
                String::new(),
                cx,
            )
        })
    });
    capture
        .until("The Google pool has its saved key", |cx| {
            page.read_with(cx, |page, _| page.view().logins.len() > before)
        })
        .expect("the shared account tile appears for the real pool record");
    capture.settle("Saved Gemini API key");
    capture.save_png(&out.join("accounts-google-managed-key.png"));
}
