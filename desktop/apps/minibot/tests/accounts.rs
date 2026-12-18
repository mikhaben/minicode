mod account_support;

use account_support::{click, machine, mount, seed, until};
use gpui::{Modifiers, TestAppContext, point, px};
use minibot_native::accounts::{AccountEvent, Accounts};
use minicode_app_client::accounts::{Dialog, Op, PlaceDraft};
use minicode_app_client::rules::accounts::PlaceAction;
use minicode_connection::accounts::uncertain_text;
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_protocol::accounts::{
    AccountProvider, AccountView, AccountsSnapshot, SignInFlow, UsageReport,
};
use serde_json::json;

fn login(places: &[&str]) -> AccountView {
    serde_json::from_value(json!({"id":"login-one","provider":"claude","kind":"oauth","identityKey":"synthetic","placeIds":places,"createdAt":0,"pooled":true,"status":"ok"})).expect("synthetic account")
}

fn snapshot(value: serde_json::Value) -> AccountsSnapshot {
    serde_json::from_value(value).expect("synthetic snapshot")
}

fn usage(value: serde_json::Value) -> UsageReport {
    serde_json::from_value(value).expect("synthetic usage")
}

fn offline() -> MachineId {
    MachineId("offline".into())
}

fn dialog(accounts: &gpui::Entity<Accounts>, cx: &mut gpui::VisualTestContext) -> Option<Dialog> {
    accounts.read_with(cx, |accounts, _| accounts.dialog().cloned())
}

fn open(accounts: &gpui::Entity<Accounts>, dialog: Dialog, cx: &mut gpui::VisualTestContext) {
    accounts.update(cx, |accounts, cx| {
        accounts
            .session
            .update(cx, |session, cx| session.open(dialog, cx))
    });
    cx.run_until_parked();
}

#[gpui::test]
fn forgetting_an_active_login_is_blocked_with_park_it_first(cx: &mut TestAppContext) {
    let machine = machine(cx);
    let (accounts, cx) = mount(cx, &machine, MachineId::local(), |_, _| {});
    accounts.update(cx, |accounts, cx| {
        accounts.open_forget(&login(&["claude"]), cx)
    });
    cx.run_until_parked();
    assert!(
        matches!(dialog(&accounts, cx), Some(Dialog::Blocked(issue)) if issue == "Park it first")
    );
    accounts.update(cx, |accounts, cx| accounts.open_forget(&login(&[]), cx));
    cx.run_until_parked();
    assert!(
        matches!(dialog(&accounts, cx), Some(Dialog::Forget { account, .. }) if account == "login-one")
    );
}

#[gpui::test]
fn a_parked_login_offers_use_and_opens_a_destination_picker(cx: &mut TestAppContext) {
    let machine = machine(cx);
    let (accounts, cx) = mount(cx, &machine, MachineId::local(), |accounts, cx| {
        seed(accounts, cx, |store| {
            store.snapshots.insert(AccountProvider::Claude, snapshot(json!({"accounts":[login(&[])],"places":[{"id":"destination","provider":"claude","path":"/synthetic","native":true,"liveSessions":0,"harness":"claude","label":"Claude","spawnable":true}],"manager":{"status":"managing"}})));
        })
    });
    click(cx, "more-login-one");
    click(cx, "use-login-one");
    assert!(matches!(
        dialog(&accounts, cx),
        Some(Dialog::Place(draft)) if draft.account == "login-one" && draft.action != PlaceAction::Park
    ));
}

#[gpui::test]
fn secret_entry_submits_normalized_input_and_clears_it_between_dialogs(cx: &mut TestAppContext) {
    let machine = machine(cx);
    let faults = machine.faults();
    let (accounts, cx) = mount(cx, &machine, MachineId::local(), |_, _| {});
    for input in [" synthetic key ", "another"] {
        faults.send(json!({"action": "hold", "method": "accounts.addToken"}));
        open(
            &accounts,
            Dialog::Secret {
                provider: AccountProvider::Opencode,
                account: None,
            },
            cx,
        );
        let input_bounds = cx.debug_bounds("account-secret").expect("secret field");
        cx.simulate_click(
            input_bounds.center() - point(px(40.), px(0.)),
            Modifiers::none(),
        );
        cx.simulate_input(input);
        click(cx, "submit-account-secret");
        accounts.read_with(cx, |accounts, _| {
            assert!(matches!(accounts.dialog(), Some(Dialog::Secret { .. })));
            assert!(
                accounts
                    .f
                    .jobs
                    .running(AccountProvider::Opencode, &Op::Token(None))
            );
        });
        accounts.update(cx, |accounts, cx| {
            accounts.dismiss_dialog(cx);
        });
        faults.send(json!({"action": "release", "method": "accounts.addToken"}));
        until(cx, "the held token check ends", |cx| {
            !accounts
                .read(cx)
                .f
                .jobs
                .running(AccountProvider::Opencode, &Op::Token(None))
        });
    }
    let sent: Vec<_> = machine
        .calls("accounts.addToken")
        .iter()
        .map(|call| {
            call["params"]["token"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        })
        .collect();
    assert_eq!(sent, vec!["synthetickey", "another"]);
}

#[gpui::test]
fn dismissing_a_page_notice_leaves_the_account_dialog_alone(cx: &mut TestAppContext) {
    let machine = machine(cx);
    let (accounts, cx) = mount(cx, &machine, MachineId::local(), |accounts, cx| {
        seed(accounts, cx, |_| {});
        accounts.session.update(cx, |session, cx| {
            session.set_error(Some("Refresh refused".into()), cx)
        });
    });
    click(cx, "accounts-dismiss-notice");
    accounts.read_with(cx, |accounts, _| assert!(accounts.error().is_none()));
}

fn reset_login(
    provider: &str,
    place: &str,
    resets: serde_json::Value,
) -> (AccountsSnapshot, UsageReport) {
    (
        snapshot(json!({
            "accounts":[{"id":"pool-login","provider":provider,"kind":"oauth","identityKey":"expected-identity","placeIds":[place],"createdAt":0,"pooled":true,"status":"ok"}],
            "places":[{"id":place,"provider":provider,"path":"/synthetic","native":true,"liveSessions":0,"harness":provider,"label":"Synthetic","spawnable":true,"login":{"kind":"oauth","accountId":"pool-login"}}],
            "manager":{"status":"managing"}
        })),
        usage(json!({"windows":[],"resets":resets})),
    )
}

fn reset_menu<'a>(
    cx: &'a mut TestAppContext,
    machine: &account_support::Machine,
    provider: AccountProvider,
    resets: serde_json::Value,
) -> (gpui::Entity<Accounts>, &'a mut gpui::VisualTestContext) {
    let name = if provider == AccountProvider::Codex {
        "codex"
    } else {
        "claude"
    };
    let place = format!("{name}-place");
    let (snapshot, report) = reset_login(name, &place, resets);
    let key = format!("{name}:{place}");
    let (accounts, cx) = mount(cx, machine, MachineId::local(), move |accounts, cx| {
        seed(accounts, cx, |store| {
            store.snapshots.insert(provider, snapshot);
            store.usage.insert(key, report);
        })
    });
    click(cx, "more-pool-login");
    click(cx, "reset-pool-login");
    (accounts, cx)
}

fn resets_sent(machine: &account_support::Machine) -> Vec<serde_json::Value> {
    machine
        .calls("usage.codex.consumeResetCredit")
        .into_iter()
        .map(|call| call["params"].clone())
        .collect()
}

#[gpui::test]
fn reset_credit_requires_confirmation_and_keeps_the_place_and_identity(cx: &mut TestAppContext) {
    let machine = machine(cx);
    let (_, cx) = reset_menu(
        cx,
        &machine,
        AccountProvider::Codex,
        json!([{"id":"credit-one","title":"Full reset"}]),
    );
    assert!(resets_sent(&machine).is_empty());
    click(cx, "confirm-account-reset");
    until(cx, "the reset reaches the machine", |_| {
        !resets_sent(&machine).is_empty()
    });
    let sent = &resets_sent(&machine)[0];
    assert_eq!(sent["provider"], "codex");
    assert_eq!(sent["accountId"], "codex-place");
    assert_eq!(sent["expectedIdentityKey"], "expected-identity");
    assert_eq!(sent["creditId"], "credit-one");
}

#[gpui::test]
fn a_claude_reset_is_used_through_its_folder_after_confirmation(cx: &mut TestAppContext) {
    let machine = machine(cx);
    let (_, cx) = reset_menu(
        cx,
        &machine,
        AccountProvider::Claude,
        json!([
            {"id":"grant-b","title":"Fable reset","expiresAt":1,"unavailable":"Usable once you reach a limit it refills"},
            {"id":"grant-a","title":"New model launch: one Fable reset","expiresAt":2}
        ]),
    );
    assert!(resets_sent(&machine).is_empty());
    click(cx, "confirm-account-reset");
    until(cx, "the reset reaches the machine", |_| {
        !resets_sent(&machine).is_empty()
    });
    let sent = &resets_sent(&machine)[0];
    assert_eq!(sent["provider"], "claude");
    assert_eq!(sent["accountId"], "claude-place");
    assert_eq!(sent["creditId"], "grant-a");
}

#[gpui::test]
fn a_held_back_claude_reset_shows_why_and_cannot_be_used(cx: &mut TestAppContext) {
    let machine = machine(cx);
    let (_, cx) = reset_menu(
        cx,
        &machine,
        AccountProvider::Claude,
        json!([{"id":"grant-b","title":"Fable reset","unavailable":"Usable once you reach a limit it refills"}]),
    );
    assert!(cx.debug_bounds("confirm-account-reset").is_none());
    assert!(resets_sent(&machine).is_empty());
}

fn press_codex_reset(
    cx: &mut TestAppContext,
    machine: &account_support::Machine,
) -> Option<String> {
    let (accounts, cx) = reset_menu(
        cx,
        machine,
        AccountProvider::Codex,
        json!([{"id":"credit-one","title":"Full reset"}]),
    );
    click(cx, "confirm-account-reset");
    until(cx, "the reset ends", |cx| {
        !accounts
            .read(cx)
            .f
            .jobs
            .any_running(AccountProvider::Codex, |op| matches!(op, Op::Reset(_)))
    });
    accounts.read_with(cx, |accounts, _| accounts.error().cloned())
}

fn reset_keys(machine: &account_support::Machine) -> Vec<String> {
    resets_sent(machine)
        .iter()
        .map(|sent| {
            sent["idempotencyKey"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        })
        .collect()
}

#[gpui::test]
fn an_uncertain_reset_stays_blocked_after_settings_reopen_and_a_machine_switch(
    cx: &mut TestAppContext,
) {
    let machine = machine(cx);
    machine.faults().send(json!({"action":"fail","method":"usage.codex.consumeResetCredit",
        "error":{"code":"unavailable","message":"Synthetic lost reply","retryable":true,"uncertain":true}}));
    let blocked = Some(uncertain_text(AccountProvider::Codex).to_owned());
    assert_eq!(press_codex_reset(cx, &machine), blocked);
    assert_eq!(resets_sent(&machine).len(), 1);
    assert_eq!(
        press_codex_reset(cx, &machine),
        blocked,
        "Settings reopened"
    );
    mount(cx, &machine, offline(), |_, _| {});
    assert_eq!(
        press_codex_reset(cx, &machine),
        blocked,
        "back from another machine"
    );
    assert_eq!(
        resets_sent(&machine).len(),
        1,
        "no second spend while uncertain"
    );
}

#[gpui::test]
fn a_failed_reset_keeps_its_key_after_settings_reopen(cx: &mut TestAppContext) {
    let machine = machine(cx);
    machine.faults().send(json!({"action":"fail","method":"usage.codex.consumeResetCredit",
        "error":{"code":"unavailable","message":"Synthetic refusal","retryable":true,"uncertain":false}}));
    assert_eq!(
        press_codex_reset(cx, &machine).as_deref(),
        Some("Synthetic refusal")
    );
    press_codex_reset(cx, &machine);
    let keys = reset_keys(&machine);
    assert_eq!(keys.len(), 2);
    assert_eq!(keys[0], keys[1], "the retry reuses the first key");
}

fn activations(machine: &account_support::Machine) -> Vec<serde_json::Value> {
    machine
        .calls("accounts.activate")
        .into_iter()
        .map(|call| call["params"].clone())
        .collect()
}

#[gpui::test]
fn using_an_oauth_login_behind_a_token_asks_and_keeps_the_chosen_session_policy(
    cx: &mut TestAppContext,
) {
    let machine = machine(cx);
    let (accounts, cx) = mount(cx, &machine, MachineId::local(), |accounts, cx| {
        seed(accounts, cx, |store| {
            store.snapshots.insert(AccountProvider::Claude, snapshot(json!({
                "accounts":[{"id":"own","provider":"claude","kind":"oauth","identityKey":"own","placeIds":["native"],"createdAt":0,"pooled":true,"status":"ok"},{"id":"token","provider":"claude","kind":"token","identityKey":"token","placeIds":["native"],"createdAt":0,"pooled":true,"status":"ok"}],
                "places":[{"id":"native","provider":"claude","path":"/synthetic","native":true,"liveSessions":2,"harness":"claude","label":"Claude","spawnable":true,"login":{"kind":"token","accountId":"token"}}],"manager":{"status":"managing"}
            })));
        })
    });
    for (index, keep) in [true, false].into_iter().enumerate() {
        click(cx, "more-own");
        click(cx, "use-own");
        assert_eq!(activations(&machine).len(), index);
        click(
            cx,
            if keep {
                "use-own-true"
            } else {
                "use-own-false"
            },
        );
        until(cx, "the activation ends", |cx| {
            !accounts
                .read(cx)
                .f
                .jobs
                .running(AccountProvider::Claude, &Op::Place("own".into()))
                && activations(&machine).len() == index + 1
        });
        accounts.update(cx, |accounts, cx| {
            accounts.session.update(cx, |session, cx| {
                session.dismiss_failure(AccountProvider::Claude, "own", cx)
            })
        });
    }
    let sent: Vec<_> = activations(&machine)
        .iter()
        .map(|params| {
            (
                params["accountId"].clone(),
                params["placeId"].clone(),
                params["keepRunning"].clone(),
                params["force"].clone(),
            )
        })
        .collect();
    assert_eq!(
        sent,
        vec![
            (json!("own"), json!("native"), json!(true), json!(false)),
            (json!("own"), json!("native"), json!(false), json!(true)),
        ]
    );
}

#[gpui::test]
fn a_full_login_switches_to_the_healthy_parked_login_after_confirmation(cx: &mut TestAppContext) {
    let machine = machine(cx);
    let report = |used| {
        usage(
            json!({"windows":[{"kind":"weekly","label":"Weekly","usedPercent":used,"windowMinutes":10080}],"resets":[]}),
        )
    };
    let (accounts, cx) = mount(cx, &machine, MachineId::local(), move |accounts, cx| {
        seed(accounts, cx, |store| {
            store.snapshots.insert(AccountProvider::Claude, snapshot(json!({
                "accounts":[{"id":"full","provider":"claude","kind":"oauth","identityKey":"full","placeIds":["native"],"createdAt":0,"pooled":true,"status":"ok"},{"id":"healthy","provider":"claude","kind":"oauth","identityKey":"healthy","placeIds":[],"createdAt":0,"pooled":true,"status":"ok"}],
                "places":[{"id":"native","provider":"claude","path":"/synthetic","native":true,"liveSessions":2,"harness":"claude","label":"Claude","spawnable":true,"login":{"kind":"oauth","accountId":"full"}}],"manager":{"status":"managing"}
            })));
            store.usage.insert("claude:native".into(), report(100));
            store.usage.insert("claude:pool:healthy".into(), report(25));
        })
    });
    click(cx, "more-full");
    click(cx, "use-full");
    assert!(matches!(
        dialog(&accounts, cx),
        Some(Dialog::Place(draft)) if draft.account == "healthy" && draft.to == "native"
    ));
    assert!(activations(&machine).is_empty());
    click(cx, "confirm-place");
    until(cx, "the switch reaches the machine", |_| {
        !activations(&machine).is_empty()
    });
    let sent = &activations(&machine)[0];
    assert_eq!(sent["accountId"], "healthy");
    assert_eq!(sent["placeId"], "native");
    assert_eq!(sent["force"], true);
}

fn sign_in_starts(machine: &account_support::Machine) -> Vec<serde_json::Value> {
    machine
        .calls("accounts.signin.start")
        .into_iter()
        .map(|call| call["params"].clone())
        .collect()
}

#[gpui::test]
fn codex_on_this_mac_can_choose_a_device_code_instead_of_loopback(cx: &mut TestAppContext) {
    let machine = machine(cx);
    let (_, cx) = mount(cx, &machine, MachineId::local(), |accounts, cx| {
        accounts.local = true;
        accounts.open_add(AccountProvider::Codex, None, cx);
    });
    assert!(cx.debug_bounds("add-account-token").is_none());
    click(cx, "signin-device-code");
    until(cx, "the device-code sign-in starts", |_| {
        !sign_in_starts(&machine).is_empty()
    });
    let sent = &sign_in_starts(&machine)[0];
    assert_eq!(sent["provider"], "codex");
    assert_eq!(sent["flow"], "device");
}

#[gpui::test]
fn claude_on_this_mac_can_choose_a_manual_code_for_reauthentication(cx: &mut TestAppContext) {
    let machine = machine(cx);
    let (_, cx) = mount(cx, &machine, MachineId::local(), |accounts, cx| {
        accounts.local = true;
        accounts.open_add(AccountProvider::Claude, Some("held-login".into()), cx);
    });
    click(cx, "signin-manual-code");
    until(cx, "the manual-code sign-in starts", |_| {
        !sign_in_starts(&machine).is_empty()
    });
    let sent = &sign_in_starts(&machine)[0];
    assert_eq!(sent["provider"], "claude");
    assert_eq!(sent["flow"], "code");
    assert_eq!(sent["accountId"], "held-login");
}

#[gpui::test]
fn a_browser_signin_can_submit_a_failed_callback_without_restarting(cx: &mut TestAppContext) {
    let machine = machine(cx);
    let callback = "https://localhost:49152/callback?code=synthetic&state=synthetic";
    let (accounts, cx) = mount(cx, &machine, MachineId::local(), |_, _| {});
    open(
        &accounts,
        Dialog::SignIn(
            serde_json::from_value(json!({
                "signinId":"attempt","provider":"claude","flow":"loopback","state":"waiting",
                "url":"https://example.invalid/authorize"
            }))
            .expect("synthetic loopback sign-in"),
        ),
        cx,
    );
    assert!(cx.debug_bounds("copy-signin-link").is_some());
    let input = cx
        .debug_bounds("signin-code-field")
        .expect("callback field");
    cx.simulate_click(input.center() - point(px(40.), px(0.)), Modifiers::none());
    cx.simulate_input(callback);
    click(cx, "submit-signin-code");
    until(cx, "the callback reaches the same attempt", |_| {
        !machine.calls("accounts.signin.code").is_empty()
    });
    let sent = &machine.calls("accounts.signin.code")[0]["params"];
    assert_eq!(sent["signinId"], "attempt");
    assert_eq!(sent["code"], callback);
}

#[gpui::test]
fn a_new_running_chat_requires_a_second_confirmation_before_force(cx: &mut TestAppContext) {
    let machine = machine(cx);
    let (accounts, cx) = mount(cx, &machine, MachineId::local(), |accounts, cx| {
        seed(accounts, cx, |store| {
            store.snapshots.insert(AccountProvider::Claude, snapshot(json!({
                "accounts":[login(&["native"])],
                "places":[{"id":"native","provider":"claude","path":"/synthetic","native":true,"liveSessions":1,"harness":"claude","label":"Claude","spawnable":true,"login":{"kind":"oauth","accountId":"login-one"}}],
                "manager":{"status":"managing"}
            })));
        })
    });
    let parked = PlaceDraft {
        provider: AccountProvider::Claude,
        account: "login-one".into(),
        action: PlaceAction::Park,
        from: "native".into(),
        to: "native".into(),
        keep: false,
        force: false,
    };
    open(
        &accounts,
        Dialog::Race {
            draft: parked,
            message: "A synthetic chat started".into(),
        },
        cx,
    );
    assert!(machine.calls("accounts.park").is_empty());
    click(cx, "confirm-account-race");
    until(cx, "the forced park reaches the machine", |_| {
        !machine.calls("accounts.park").is_empty()
    });
    assert_eq!(machine.calls("accounts.park")[0]["params"]["force"], true);
}

#[gpui::test]
fn adding_a_new_login_does_not_keep_a_previous_reauthentication_identity(cx: &mut TestAppContext) {
    let machine = machine(cx);
    let (accounts, cx) = mount(cx, &machine, MachineId::local(), |accounts, cx| {
        accounts.open_add(AccountProvider::Claude, Some("previous".into()), cx);
    });
    assert!(
        cx.debug_bounds("add-account-token").is_none(),
        "signing an existing login in again offers no new token"
    );
    accounts.update(cx, |accounts, cx| {
        accounts.open_add(AccountProvider::Claude, None, cx)
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("add-account-token").is_some(),
        "a new login no longer carries the previous login"
    );
}

#[gpui::test]
fn accounts_lists_active_logins_before_parked_ones_and_blocks_offline_changes(
    cx: &mut TestAppContext,
) {
    let machine = machine(cx);
    let mut active = login(&["native"]);
    active.id = "active".into();
    let mut parked = login(&[]);
    parked.id = "parked".into();
    let listed = snapshot(json!({
        "accounts": [parked, active],
        "places": [{"id":"native","provider":"claude","path":"/synthetic","native":true,"liveSessions":0,"harness":"claude","label":"Claude","spawnable":true}],
        "manager": {"status":"managing"}
    }));
    let (accounts, cx) = mount(cx, &machine, offline(), move |accounts, cx| {
        seed(accounts, cx, |store| {
            store.snapshots.insert(AccountProvider::Claude, listed);
        })
    });
    let active = cx.debug_bounds("more-active").expect("active login");
    let parked = cx.debug_bounds("more-parked").expect("parked login");
    assert!(
        active.origin.y < parked.origin.y
            || active.origin.y == parked.origin.y && active.origin.x < parked.origin.x
    );
    click(cx, "add-account");
    assert!(
        dialog(&accounts, cx).is_none(),
        "offline Add cannot open a mutation dialog"
    );
}

#[gpui::test]
fn an_offline_login_menu_still_dismisses_its_failure_without_enabling_mutations(
    cx: &mut TestAppContext,
) {
    let machine = machine(cx);
    let faults = machine.faults();
    faults.send(json!({"action":"fail","method":"accounts.forget",
        "error":{"code":"unavailable","message":"Synthetic refusal","retryable":false,"uncertain":false}}));
    let (accounts, cx) = mount(cx, &machine, MachineId::local(), |accounts, cx| {
        seed(accounts, cx, |store| {
            store.snapshots.insert(
                AccountProvider::Claude,
                snapshot(json!({"accounts": [login(&[])], "places": [], "manager": {"status":"managing"}})),
            );
        })
    });
    accounts.update(cx, |accounts, cx| {
        accounts.session.update(cx, |session, cx| {
            session.forget(AccountProvider::Claude, "login-one".into(), cx)
        })
    });
    until(cx, "the refusal is kept on the login", |cx| {
        accounts
            .read(cx)
            .f
            .jobs
            .failure(AccountProvider::Claude, "login-one")
            .is_some()
    });
    faults.drop_link();
    until(cx, "the machine goes offline", |cx| {
        !accounts.read(cx).f.online
    });
    click(cx, "more-login-one");
    click(cx, "rename-login-one");
    assert!(dialog(&accounts, cx).is_none());
    click(cx, "dismiss-login-one");
    accounts.read_with(cx, |accounts, _| {
        assert!(
            accounts
                .f
                .jobs
                .failure(AccountProvider::Claude, "login-one")
                .is_none(),
            "Dismiss is device-local, not a gated machine mutation"
        )
    });
    faults.release_link();
}

#[gpui::test]
fn offline_changes_and_sign_in_starts_say_why_in_minibots_words(cx: &mut TestAppContext) {
    let machine = machine(cx);
    let (accounts, cx) = mount(cx, &machine, offline(), |accounts, cx| {
        seed(accounts, cx, |_| {})
    });
    assert!(!accounts.read_with(cx, |accounts, _| accounts.f.online));
    let error = |accounts: &gpui::Entity<Accounts>, cx: &mut gpui::VisualTestContext| {
        accounts.read_with(cx, |accounts, _| accounts.error().cloned())
    };
    accounts.update(cx, |accounts, cx| {
        accounts.session.update(cx, |session, cx| {
            session.sign_in(AccountProvider::Claude, SignInFlow::Code, None, cx)
        })
    });
    assert_eq!(
        error(&accounts, cx).as_deref(),
        Some("Can't change accounts while offline.")
    );
    accounts.update(cx, |accounts, cx| {
        accounts.session.update(cx, |session, cx| {
            session.set_error(None, cx);
            session.forget(AccountProvider::Claude, "login-one".into(), cx)
        })
    });
    assert_eq!(
        error(&accounts, cx).as_deref(),
        Some("Can't change accounts while offline.")
    );
    assert!(machine.calls("accounts.signin.start").is_empty());
    assert!(machine.calls("accounts.forget").is_empty());
}

#[gpui::test]
fn an_empty_provider_keeps_sign_in_inside_its_compact_header(cx: &mut TestAppContext) {
    let machine = machine(cx);
    let (accounts, cx) = mount(cx, &machine, offline(), |accounts, cx| {
        seed(accounts, cx, |store| {
            store.snapshots.insert(
                AccountProvider::Claude,
                snapshot(json!({"accounts": [], "places": [], "manager": {"status":"managing"}})),
            );
        })
    });
    let header = cx.debug_bounds("provider-Claude").expect("provider header");
    let signin = cx.debug_bounds("add-Claude").expect("Sign in");
    assert!(
        header.contains(&signin.center()),
        "Sign in shares the provider header, not a separate empty row: {header:?}, {signin:?}"
    );
    cx.simulate_click(signin.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(dialog(&accounts, cx).is_none());
}

#[gpui::test]
fn control_audit_account_header_rotation_and_each_login_menu_emit_their_effects(
    cx: &mut TestAppContext,
) {
    let machine = machine(cx);
    let cards = |provider: &str, ids: &[&str]| {
        snapshot(json!({
            "accounts": ids.iter().map(|id| json!({"id": id, "provider": provider, "kind": "oauth", "identityKey": id, "placeIds": [], "createdAt": 0, "pooled": true, "status": "ok"})).collect::<Vec<_>>(),
            "places": [], "manager": {"status": "managing"}
        }))
    };
    let (claude, codex) = (
        cards("claude", &["personal", "ada"]),
        cards("codex", &["demo"]),
    );
    let (accounts, cx) = mount(cx, &machine, MachineId::local(), move |accounts, cx| {
        accounts.machines = vec![
            (MachineId::local(), "Atlas".into()),
            (MachineId("boreal".into()), "Boreal".into()),
        ];
        seed(accounts, cx, |store| {
            store.snapshots.insert(AccountProvider::Claude, claude);
            store.snapshots.insert(AccountProvider::Codex, codex);
        })
    });
    cx.simulate_resize(gpui::size(px(1200.), px(1200.)));
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let received = events.clone();
    cx.update(|_, cx| {
        cx.subscribe(&accounts, move |_, event: &AccountEvent, _| {
            received.borrow_mut().push(event.clone());
        })
        .detach()
    });
    click(cx, "account-machine-trigger");
    click(cx, "account-machine-option-1");
    assert!(
        matches!(events.borrow_mut().pop(), Some(AccountEvent::Machine(id)) if id.0 == "boreal")
    );
    click(cx, "rotation-Claude");
    until(cx, "the rotation write reaches the machine", |_| {
        !machine.calls("accounts.rotation.set").is_empty()
    });
    let rotation = &machine.calls("accounts.rotation.set")[0]["params"];
    assert_eq!(rotation["provider"], "claude");
    assert_eq!(rotation["enabled"], true);
    for id in ["add-account", "add-Claude", "add-Codex"] {
        click(cx, id);
        assert!(
            dialog(&accounts, cx).is_some(),
            "{id} opens sign-in choices"
        );
        click(cx, "cancel-account-dialog");
        assert!(dialog(&accounts, cx).is_none());
    }
    for (more, rename) in [
        ("more-personal", "rename-personal"),
        ("more-ada", "rename-ada"),
        ("more-demo", "rename-demo"),
    ] {
        click(cx, more);
        assert!(
            cx.debug_bounds(rename).is_some(),
            "{more} opens its own login menu"
        );
        click(cx, rename);
        assert!(matches!(dialog(&accounts, cx), Some(Dialog::Name { .. })));
        click(cx, "cancel-account-dialog");
    }
    click(cx, "refresh-accounts");
    until(cx, "the pressed refresh asks the machine", |_| {
        !machine.calls("accounts.keepAlive").is_empty()
    });
}

#[gpui::test]
fn activating_over_running_chats_offers_the_running_mode_as_two_choices(cx: &mut TestAppContext) {
    let machine = machine(cx);
    let (accounts, cx) = mount(cx, &machine, MachineId::local(), |accounts, cx| {
        seed(accounts, cx, |store| {
            store.snapshots.insert(AccountProvider::Claude, snapshot(json!({
                "accounts":[{"id":"login-one","provider":"claude","kind":"token","identityKey":"token:login-one","placeIds":[],"createdAt":0,"pooled":true,"status":"ok"}],
                "places":[
                    {"id":"busy","provider":"claude","path":"/synthetic","native":true,"liveSessions":2,"harness":"claude","label":"Claude","spawnable":true}
                ],
                "manager":{"status":"managing"}
            })));
        })
    });
    open(
        &accounts,
        Dialog::Place(PlaceDraft {
            provider: AccountProvider::Claude,
            account: "login-one".into(),
            action: PlaceAction::Activate,
            from: String::new(),
            to: "busy".into(),
            keep: false,
            force: false,
        }),
        cx,
    );
    let keep = |accounts: &gpui::Entity<Accounts>, cx: &mut gpui::VisualTestContext| match dialog(
        accounts, cx,
    ) {
        Some(Dialog::Place(draft)) => draft.keep,
        _ => panic!("the Place dialog stays open"),
    };
    for (row, kept) in [
        ("keep-running", true),
        ("keep-running", true),
        ("stop-running", false),
    ] {
        click(cx, row);
        assert_eq!(
            keep(&accounts, cx),
            kept,
            "{row} sets the mode, it does not toggle"
        );
    }
    accounts.update(cx, |accounts, cx| {
        accounts.session.update(cx, |session, cx| {
            let store = session.store_mut();
            for place in &mut store
                .snapshots
                .get_mut(&AccountProvider::Claude)
                .expect("seeded Claude accounts")
                .places
            {
                place.live_sessions = 0;
            }
            cx.notify();
        })
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("keep-running").is_none(),
        "no running chats, no choice"
    );
}

#[gpui::test]
fn two_providers_still_reading_each_draw_their_own_placeholder(cx: &mut TestAppContext) {
    let machine = machine(cx);
    let (_, cx) = mount(cx, &machine, offline(), |accounts, cx| {
        seed(accounts, cx, |store| {
            store.snapshots.insert(
                AccountProvider::Claude,
                snapshot(
                    json!({"accounts":[login(&[])],"places":[],"manager":{"status":"managing"}}),
                ),
            );
        })
    });
    cx.simulate_a11y_activation();
    cx.run_until_parked();
    for id in ["accounts-reading-Codex", "accounts-reading-Opencode"] {
        assert!(cx.debug_bounds(id).is_some(), "{id} is drawn");
    }
}
