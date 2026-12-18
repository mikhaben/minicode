use super::*;
use gpui::{AppContext, TestAppContext};
use minicode_connection::machines::{MachineId, Machines};
use serde_json::json;

fn page(
    cx: &mut TestAppContext,
    provider: AccountProvider,
) -> (Entity<AccountsPage>, tokio::runtime::Runtime) {
    let runtime = minicode_connection::runtime().expect("synthetic connection runtime");
    let machines =
        cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
    let page = cx.new(|cx| {
        AccountsPage::new(
            Machine {
                machines,
                id: MachineId::local(),
            },
            provider,
            cx,
        )
    });
    (page, runtime)
}

fn progress(state: &str) -> SignInProgress {
    serde_json::from_value(
        json!({ "signinId":"one", "provider":"claude", "flow":"code", "state":state }),
    )
    .expect("synthetic sign-in")
}

fn receive(
    page: &mut AccountsPage,
    progress: Option<SignInProgress>,
    cx: &mut Context<AccountsPage>,
) {
    let provider = page.provider;
    page.session.update(cx, |session, cx| {
        session.receive_sign_in(provider, progress);
        cx.notify();
    });
}

fn secret(provider: AccountProvider) -> Dialog {
    Dialog::Secret {
        provider,
        account: None,
    }
}

#[gpui::test]
fn expired_device_signin_offers_a_new_code_instead_of_copy_or_open(cx: &mut TestAppContext) {
    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    cx.update(minicode_ui::locator::start_locating);
    let (_, cx) = cx.add_window_view(|_, cx| {
        let mut page = AccountsPage::new(fixture.machine.clone(), AccountProvider::Codex, cx);
        page.dialog_only = true;
        page.open_dialog(Dialog::SignIn(serde_json::from_value(json!({"signinId":"expired", "provider":"codex", "flow":"device", "state":"expired", "userCode":"ABCD-EFGH", "url":"https://example.invalid/device"})).expect("valid synthetic fixture")), cx);
        page
    });
    cx.run_until_parked();
    let locate = |cx: &mut gpui::VisualTestContext, id: &str| {
        minicode_launch::testing::locate(cx, &minicode_ui::locator::Find::Id(id.into()), None)
    };
    assert!(locate(cx, "new-device-code").is_some());
    assert!(locate(cx, "copy-signin-code").is_none());
    assert!(locate(cx, "signin-url").is_none());
}

#[gpui::test]
fn a_background_account_snapshot_does_not_hide_a_refused_action(cx: &mut TestAppContext) {
    let (page, _runtime) = page(cx, AccountProvider::Claude);
    page.update(cx, |page, cx| {
        page.set_error(Some("The account change was refused".into()), cx);
        page.session.update(cx, |session, cx| {
            session.receive_accounts(
                AccountProvider::Claude,
                serde_json::from_value(
                    json!({ "accounts":[], "places":[], "manager":{"status":"managing"} }),
                )
                .expect("synthetic snapshot"),
                cx,
            )
        });
    });
    page.read_with(cx, |page, _| {
        assert_eq!(
            page.error().as_deref(),
            Some("The account change was refused")
        );
    });
}

#[gpui::test]
fn account_cards_use_the_machine_labels_instead_of_discarding_them(cx: &mut TestAppContext) {
    let (page, _runtime) = page(cx, AccountProvider::Claude);
    page.update(cx, |page, cx| {
        page.session.update(cx, |session, cx| {
            let store = session.store_mut();
            store.receive_accounts(AccountProvider::Claude, serde_json::from_value(json!({
                "accounts":[{"id":"login-one","provider":"claude","kind":"oauth","identityKey":"synthetic","placeIds":[],"createdAt":0,"pooled":true,"status":"ok"}],
                "places":[], "manager":{"status":"managing"}
            })).expect("synthetic account snapshot"));
            store.receive_settings(
                [(rules::account_label_key("login-one"), "Work account".to_owned())].into(),
                false,
            );
            cx.notify();
        });
    });
    page.read_with(cx, |page, _| {
        assert_eq!(page.view().logins[0].display_name("claude"), "Work account");
    });
}

#[gpui::test]
fn a_partial_setup_token_is_rejected_before_any_command_is_started(cx: &mut TestAppContext) {
    let (page, _runtime) = page(cx, AccountProvider::Claude);
    page.update(cx, |page, cx| {
        page.open_dialog(secret(AccountProvider::Claude), cx);
        page.secret
            .update(cx, |field, cx| field.set_text("wrong-token", cx));
        page.confirm(cx);
    });
    page.read_with(cx, |page, _| {
        assert!(!page.busy());
        assert!(!page.running(&Op::Token(None)));
        assert!(page.error().is_some());
        assert!(matches!(
            page.dialog(),
            Some(Dialog::Secret { account: None, .. })
        ));
    });
}

#[gpui::test]
fn opening_another_secret_clears_the_previous_reveal_and_copy_acknowledgement(
    cx: &mut TestAppContext,
) {
    let (page, _runtime) = page(cx, AccountProvider::Codex);
    let generation = page.update(cx, |page, cx| {
        page.open_dialog(
            Dialog::Reveal {
                provider: AccountProvider::Codex,
                account: "login-one".into(),
                value: None,
            },
            cx,
        );
        page.copied = true;
        page.secret.update(cx, |field, cx| {
            field.set_text("synthetic-private-value", cx)
        });
        page.seen_generation
    });
    page.update(cx, |page, cx| {
        page.open_dialog(secret(AccountProvider::Codex), cx)
    });
    page.read_with(cx, |page, cx| {
        assert!(page.f.flow.generation > generation);
        assert!(!page.copied);
        assert!(page.secret.read(cx).text().is_empty());
    });
}

#[gpui::test]
fn disconnected_accounts_offer_connection_recovery_instead_of_a_permanent_loading_state(
    cx: &mut TestAppContext,
) {
    let runtime = minicode_connection::runtime().expect("synthetic connection runtime");
    let machines =
        cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
    cx.update(|cx| {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let (_, cx) = cx.add_window_view(|_, cx| {
        AccountsPage::new(
            Machine {
                machines,
                id: MachineId::local(),
            },
            AccountProvider::Claude,
            cx,
        )
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("accounts-offline").is_some());
}

#[gpui::test]
fn a_rejected_signin_code_stays_editable_in_the_existing_flow(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("synthetic runtime");
    let machines =
        cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
    cx.update(|cx| {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let (_, cx) = cx.add_window_view(|_, cx| {
        let mut page = AccountsPage::new(
            Machine {
                machines,
                id: MachineId::local(),
            },
            AccountProvider::Claude,
            cx,
        );
        page.dialog_only = true;
        let mut rejected = progress("failed");
        rejected.reason = Some("code_rejected".into());
        receive(&mut page, Some(progress("awaitingCode")), cx);
        page.open_dialog(Dialog::SignIn(progress("awaitingCode")), cx);
        receive(&mut page, Some(rejected), cx);
        page
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("signin-code-entry").is_some());
}

fn dialog_window(
    cx: &mut TestAppContext,
    open: impl FnOnce(&mut AccountsPage, &mut Context<AccountsPage>) + 'static,
) -> (tokio::runtime::Runtime, &mut gpui::VisualTestContext) {
    let runtime = minicode_connection::runtime().expect("synthetic runtime");
    let machines =
        cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
    cx.update(|cx| {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let (_, cx) = cx.add_window_view(|_, cx| {
        let mut page = AccountsPage::new(
            Machine {
                machines,
                id: MachineId::local(),
            },
            AccountProvider::Claude,
            cx,
        );
        page.dialog_only = true;
        open(&mut page, cx);
        page
    });
    cx.run_until_parked();
    (runtime, cx)
}

#[gpui::test]
fn the_token_name_uses_the_same_input_frame_as_the_token(cx: &mut TestAppContext) {
    let (_runtime, cx) = dialog_window(cx, |page, cx| {
        page.open_dialog(secret(AccountProvider::Claude), cx)
    });
    let name = cx
        .debug_bounds("account-token-name")
        .expect("the name field draws an input frame");
    let token = cx
        .debug_bounds("account-secret")
        .expect("the token field draws an input frame");
    assert_eq!(name.size, token.size);
    assert_eq!(name.origin.x, token.origin.x);
}

#[gpui::test]
fn browser_signin_opens_and_copies_its_link_from_one_row(cx: &mut TestAppContext) {
    cx.update(minicode_ui::locator::start_locating);
    let (_runtime, cx) = dialog_window(cx, |page, cx| {
        let mut waiting = progress("waiting");
        waiting.flow = SignInFlow::Loopback;
        waiting.url = Some("https://example.invalid/authorize".into());
        receive(page, Some(waiting.clone()), cx);
        page.open_dialog(Dialog::SignIn(waiting), cx);
    });
    let mut bounds = |id: &str| {
        minicode_launch::testing::locate(cx, &minicode_ui::locator::Find::Id(id.into()), None)
            .map(|found| found.bounds)
    };
    let open = bounds("signin-url").expect("Open browser shows");
    let copy = bounds("copy-signin-link").expect("the copy button shows");
    assert_eq!(open.center().y, copy.center().y);
    assert!(copy.origin.x > open.origin.x);
    assert!(
        cx.debug_bounds("signin-callback-entry").is_some(),
        "the callback URL field draws an input frame"
    );
}

#[cfg(target_os = "macos")]
type OpenDialog = dyn Fn(&mut AccountsPage, &mut Context<AccountsPage>);

#[cfg(target_os = "macos")]
#[test]
#[ignore = "off-screen account dialog captures; set ACCOUNT_DIALOG_CAPTURE_OUT to a scratch directory"]
fn capture_account_dialogs() {
    use crate::settings::remaining::kit_captures::capture;

    let out = std::path::PathBuf::from(
        std::env::var("ACCOUNT_DIALOG_CAPTURE_OUT").expect("ACCOUNT_DIALOG_CAPTURE_OUT"),
    );
    std::fs::create_dir_all(&out).expect("capture directory");
    let (mut capture, overview, _data, _server, _runtime) = capture(0., AccountsOverview::new);
    capture
        .app()
        .update(minicode_ui::screenshot::enter_capture_mode);
    let page_of = |provider: AccountProvider, capture: &mut minicode_launch::headless::Capture| {
        overview.read_with(capture.app(), |overview, cx| {
            overview
                .pages
                .iter()
                .find(|page| page.read(cx).provider == provider)
                .expect("the provider has a page")
                .clone()
        })
    };
    let claude = page_of(AccountProvider::Claude, &mut capture);
    capture
        .until("Claude logins loaded", |cx| {
            claude.read_with(cx, |page, _| page.f.snapshot.is_some() && page.f.online)
        })
        .expect("the demo machine reports Claude logins");
    claude.update(capture.app(), |page, cx| {
        page.add_menu = true;
        cx.notify();
    });
    capture.settle("Claude Add login menu");
    capture.save_png(&out.join("claude-add-menu.png"));
    let shots: [(&str, Box<OpenDialog>); 3] = [
        (
            "claude-setup-token",
            Box::new(|page, cx| {
                page.open_dialog(secret(AccountProvider::Claude), cx);
                page.token_name
                    .update(cx, |field, cx| field.set_text("Blade", cx));
                page.secret
                    .update(cx, |field, cx| field.set_text("sk-ant-oat01-synthetic", cx));
            }),
        ),
        (
            "claude-browser-signin",
            Box::new(|page, cx| {
                let mut waiting = progress("waiting");
                waiting.flow = SignInFlow::Loopback;
                waiting.url = Some("https://example.invalid/authorize".into());
                receive(page, Some(waiting.clone()), cx);
                page.open_dialog(Dialog::SignIn(waiting), cx);
            }),
        ),
        (
            "claude-code-signin",
            Box::new(|page, cx| {
                let mut waiting = progress("awaitingCode");
                waiting.url = Some("https://example.invalid/authorize".into());
                receive(page, Some(waiting.clone()), cx);
                page.open_dialog(Dialog::SignIn(waiting), cx);
            }),
        ),
    ];
    for (name, open) in shots {
        claude.update(capture.app(), |page, cx| {
            page.add_menu = false;
            if page.dialog().is_some() {
                page.close_dialog(cx);
            }
            receive(page, None, cx);
            open(page, cx);
            cx.notify();
        });
        capture.settle(name);
        capture.save_png(&out.join(format!("{name}.png")));
    }
    claude.update(capture.app(), |page, cx| {
        page.close_dialog(cx);
        receive(page, None, cx);
    });
    let codex = page_of(AccountProvider::Codex, &mut capture);
    codex.update(capture.app(), |page, cx| {
        let device: SignInProgress = serde_json::from_value(json!({"signinId":"device", "provider":"codex", "flow":"device", "state":"waiting", "userCode":"ABCD-EFGH", "url":"https://example.invalid/device"})).expect("synthetic device sign-in");
        receive(page, Some(device.clone()), cx);
        page.open_dialog(Dialog::SignIn(device), cx);
        cx.notify();
    });
    capture.settle("Codex device sign-in");
    capture.save_png(&out.join("codex-device-signin.png"));
}
