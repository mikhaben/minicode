mod account_support;

use account_support::{click, machine, mount, seed, until};
use gpui::{Modifiers, TestAppContext, point, px};
use minicode_app_client::accounts::{Dialog, PlaceDraft};
use minicode_app_client::rules::accounts::PlaceAction;
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_protocol::accounts::{AccountProvider, AccountsSnapshot};
use minicode_ui::a11y::{Control, Tree};

fn snapshot(value: serde_json::Value) -> AccountsSnapshot {
    serde_json::from_value(value).expect("synthetic snapshot")
}

fn empty(provider: &str) -> AccountsSnapshot {
    snapshot(
        serde_json::json!({"accounts":[],"places":[],"manager":{"status":"managing"},"provider":provider}),
    )
}

fn open(
    dialog: Dialog,
) -> impl FnOnce(
    &mut minibot_native::accounts::Accounts,
    &mut gpui::Context<minibot_native::accounts::Accounts>,
) {
    move |accounts, cx| {
        accounts
            .session
            .update(cx, |session, cx| session.open(dialog, cx))
    }
}

#[gpui::test]
fn google_add_offers_browser_sign_in_code_locally_and_an_api_key(cx: &mut TestAppContext) {
    let machine = machine(cx);
    let (accounts, cx) = mount(cx, &machine, MachineId::local(), |accounts, cx| {
        accounts.local = true;
        accounts.session.update(cx, |session, cx| {
            session.open(Dialog::Add(AccountProvider::Antigravity), cx)
        });
    });
    assert!(cx.debug_bounds("start-signin").is_some(), "Sign in");
    assert!(
        cx.debug_bounds("signin-manual-code").is_some(),
        "Sign in with a code on local desktop"
    );
    assert!(
        cx.debug_bounds("add-account-token").is_some(),
        "Paste API key"
    );
    accounts.update(cx, |accounts, cx| {
        accounts.local = false;
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("start-signin").is_some(), "Sign in");
    assert!(
        cx.debug_bounds("signin-manual-code").is_none(),
        "Remote sign-in uses code directly"
    );
    assert!(
        cx.debug_bounds("add-account-token").is_some(),
        "Paste API key"
    );
}

#[gpui::test]
fn a_finishing_sign_in_tile_offers_no_cancel(cx: &mut TestAppContext) {
    let machine = machine(cx);
    let (_, cx) = mount(cx, &machine, MachineId::local(), |accounts, cx| {
        seed(accounts, cx, |store| {
            store
                .snapshots
                .insert(AccountProvider::Claude, empty("claude"));
            store.sign_ins.insert(
                AccountProvider::Claude,
                serde_json::from_value(serde_json::json!({
                    "signinId":"finishing","provider":"claude","flow":"loopback","state":"exchanging",
                    "url":"https://example.invalid/authorize"
                }))
                .expect("synthetic progress"),
            );
        })
    });
    assert!(
        cx.debug_bounds("signin-open-Claude").is_some(),
        "the tile is drawn"
    );
    assert!(cx.debug_bounds("signin-cancel-Claude").is_none());
}

#[gpui::test]
fn google_sign_in_starts_loopback_locally_and_back_returns_to_add(cx: &mut TestAppContext) {
    let machine = machine(cx);
    let (accounts, cx) = mount(cx, &machine, MachineId::local(), |accounts, cx| {
        accounts.local = true;
        accounts.session.update(cx, |session, cx| {
            session.open(Dialog::Add(AccountProvider::Antigravity), cx)
        });
    });
    click(cx, "start-signin");
    until(cx, "google loopback sign-in starts", |_| {
        !machine.calls("accounts.signin.start").is_empty()
    });
    let sent = &machine.calls("accounts.signin.start")[0]["params"];
    assert_eq!(sent["provider"], "antigravity");
    assert_eq!(sent["flow"], "loopback");
    until(cx, "the started sign-in opens", |cx| {
        matches!(accounts.read(cx).dialog(), Some(Dialog::SignIn(_)))
    });
    accounts.update(cx, |accounts, cx| {
        accounts.session.update(cx, |session, cx| {
            session.open(
                Dialog::SignIn(
                    serde_json::from_value(serde_json::json!({
                        "signinId": "google-1",
                        "provider": "antigravity",
                        "flow": "loopback",
                        "state": "waiting",
                        "url": "https://accounts.google.com/o/oauth2/auth?state=synthetic"
                    }))
                    .expect("synthetic google sign-in"),
                ),
                cx,
            );
        });
    });
    cx.run_until_parked();
    click(cx, "back-signin-method");
    until(cx, "the google sign-in is cancelled", |_| {
        !machine.calls("accounts.signin.cancel").is_empty()
    });
    assert_eq!(
        machine.calls("accounts.signin.cancel")[0]["params"]["signinId"],
        "google-1"
    );
    assert!(accounts.read_with(cx, |accounts, _| {
        matches!(
            accounts.dialog(),
            Some(Dialog::Add(AccountProvider::Antigravity))
        )
    }));
}

#[gpui::test]
fn a_setup_token_at_one_folder_activates_where_the_preview_says(cx: &mut TestAppContext) {
    let machine = machine(cx);
    let (_, cx) = mount(cx, &machine, MachineId::local(), |accounts, cx| {
        seed(accounts, cx, |store| {
            store.snapshots.insert(
                AccountProvider::Claude,
                snapshot(serde_json::json!({
                    "accounts":[{"id":"token-login","provider":"claude","kind":"token","identityKey":"synthetic","placeIds":["one"],"createdAt":0,"pooled":true,"status":"ok"}],
                    "places":[
                        {"id":"one","provider":"claude","path":"/synthetic/one","native":true,"liveSessions":0,"harness":"claude","label":"Claude","spawnable":true,"login":{"kind":"token","accountId":"token-login"}},
                        {"id":"two","provider":"claude","path":"/synthetic/two","native":false,"liveSessions":0,"harness":"claude","label":"Claude","spawnable":true}
                    ],
                    "manager":{"status":"managing"}
                })),
            );
        });
        accounts.session.update(cx, |session, cx| {
            session.open(
                Dialog::Place(PlaceDraft {
                    provider: AccountProvider::Claude,
                    account: "token-login".into(),
                    action: PlaceAction::Activate,
                    from: "one".into(),
                    to: "two".into(),
                    keep: false,
                    force: false,
                }),
                cx,
            )
        });
    });
    click(cx, "confirm-place");
    until(cx, "the change reaches the machine", |_| {
        !machine.calls("accounts.activate").is_empty() || !machine.calls("accounts.move").is_empty()
    });
    assert!(
        machine.calls("accounts.move").is_empty(),
        "the preview says Activate, so no Move is sent"
    );
    let sent = &machine.calls("accounts.activate")[0]["params"];
    assert_eq!(sent["accountId"], "token-login");
    assert_eq!(sent["placeId"], "two");
}

#[gpui::test]
fn submitting_a_sign_in_code_waits_for_the_machine(cx: &mut TestAppContext) {
    let machine = machine(cx);
    let faults = machine.faults();
    faults.send(serde_json::json!({"action": "hold", "method": "accounts.signin.code"}));
    let (accounts, cx) = mount(
        cx,
        &machine,
        MachineId::local(),
        open(Dialog::SignIn(
            serde_json::from_value(serde_json::json!({
                "signinId":"code-attempt","provider":"claude","flow":"code","state":"waiting",
                "url":"https://example.invalid/authorize"
            }))
            .expect("synthetic code sign-in"),
        )),
    );
    let field = cx.debug_bounds("signin-code-field").expect("code field");
    cx.simulate_click(field.center() - point(px(40.), px(0.)), Modifiers::none());
    cx.simulate_input("synthetic-code");
    click(cx, "submit-signin-code");
    accounts.read_with(cx, |accounts, _| assert!(accounts.busy()));
    faults.send(serde_json::json!({"action": "release", "method": "accounts.signin.code"}));
}

#[gpui::test]
fn replacing_a_google_key_names_it_an_api_key(cx: &mut TestAppContext) {
    let machine = machine(cx);
    let (_, cx) = mount(
        cx,
        &machine,
        MachineId::local(),
        open(Dialog::Secret {
            provider: AccountProvider::Antigravity,
            account: Some("google-key".into()),
        }),
    );
    cx.simulate_a11y_activation();
    cx.update(|window, cx| {
        window.refresh();
        window.simulate_next_frame(cx);
    });
    let controls = cx.update(|window, _| Tree::read(window).expect("a11y tree").controls());
    assert!(
        controls.contains(&Control::new("Dialog", "API key")),
        "{controls:?}"
    );
}
