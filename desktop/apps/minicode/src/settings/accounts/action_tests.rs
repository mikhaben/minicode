use super::test_support::edit_snapshot;
use super::*;
use crate::settings::flow_tests::{Fixture, until};
use crate::settings::view::control_tests::{click, press};
use gpui::{Focusable, TestAppContext, VisualTestContext};

fn mount(cx: &mut TestAppContext) -> (Fixture, Entity<AccountsPage>, &mut VisualTestContext) {
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::field::bind_keys);
    cx.update(minicode_ui::locator::start_locating);
    let (page, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        AccountsPage::new(fixture.machine.clone(), AccountProvider::Claude, cx)
    });
    cx.simulate_a11y_activation();
    until(cx, "accounts loaded", |cx| {
        page.read(cx).f.snapshot.is_some()
    });
    (fixture, page, cx)
}

#[gpui::test]
fn rename_replaces_the_name_saves_on_blur_and_escape_cancels(cx: &mut TestAppContext) {
    let (fixture, page, cx) = mount(cx);
    press(cx, "account-actions-parked");
    click(cx, "Rename");
    minicode_launch::testing::render_frame(cx);
    assert!(
        cx.debug_bounds("save-account-name").is_none(),
        "rename is inline"
    );
    assert!(cx.update(|window, cx| page.read(cx).secret.focus_handle(cx).is_focused(window)));
    cx.simulate_keystrokes("cmd-a");
    cx.simulate_input("Renamed login");
    cx.update(|window, cx| window.focus(&page.read(cx).token_name.focus_handle(cx), cx));
    until(cx, "blur saves name", |_| {
        !fixture.calls("settings.set").is_empty()
    });
    assert_eq!(
        fixture.calls("settings.set")[0]["params"]["value"]["account:parked"],
        "Renamed login"
    );
    cx.simulate_keystrokes("escape");
    until(cx, "save settled", |cx| {
        !page.read(cx).running(&Op::Label("parked".into()))
    });
    press(cx, "account-actions-parked");
    click(cx, "Rename");
    cx.simulate_input("not saved");
    cx.simulate_keystrokes("escape");
    assert!(page.read_with(cx, |page, _| page.dialog().is_none()));
    assert_eq!(fixture.calls("settings.set").len(), 1);
}

#[gpui::test]
fn two_renames_in_flight_keep_both_names(cx: &mut TestAppContext) {
    use minicode_app_client::accounts::AccountCall;
    use minicode_connection::accounts::{AccountJobs, Run};
    use minicode_connection::minicode_protocol::settings::{
        SettingChange, SettingKey, SettingsGet, SettingsGetParams,
    };
    let (fixture, _page, cx) = mount(cx);
    let faults = fixture.faults();
    faults.send(serde_json::json!({"action": "hold", "method": "settings.set"}));
    let work =
        cx.update(|_, cx| AccountJobs::shared(&fixture.machine.machines, &fixture.machine.id, cx));
    let rename = |account: &str, label: &str| {
        let call = AccountCall::Rename {
            provider: AccountProvider::Claude,
            account: account.into(),
            label: label.into(),
        };
        Run {
            op: call.op(None),
            call,
            change: None,
            retry: None,
            ledger: None,
        }
    };
    work.update(cx, |work, cx| {
        work.run(rename("first", "First name"), cx);
    });
    until(cx, "the first write is held", |_| {
        fixture.calls("settings.set").len() == 1
    });
    work.update(cx, |work, cx| {
        work.run(rename("second", "Second name"), cx);
    });
    cx.run_until_parked();
    faults.send(serde_json::json!({"action": "release", "method": "settings.set"}));
    until(cx, "both renames settle", |cx| {
        ["first", "second"].iter().all(|account| {
            !work
                .read(cx)
                .book()
                .running(AccountProvider::Claude, &Op::Label((*account).into()))
        })
    });
    let stored = faults.call::<SettingsGet>(SettingsGetParams {
        keys: vec![SettingKey::AccountsLabels],
    });
    let labels = stored
        .values
        .into_iter()
        .find_map(|change| match change {
            SettingChange::AccountsLabels(labels) => Some(labels),
            _ => None,
        })
        .expect("accounts.labels");
    assert_eq!(
        labels.get("account:first").map(String::as_str),
        Some("First name")
    );
    assert_eq!(
        labels.get("account:second").map(String::as_str),
        Some("Second name")
    );
}

#[gpui::test]
fn park_without_running_chats_sends_the_selected_place_without_a_dialog(cx: &mut TestAppContext) {
    let (fixture, page, cx) = mount(cx);
    let id = page.read_with(cx, |page, _| {
        page.view()
            .logins
            .into_iter()
            .find(|login| !login.place_ids.is_empty())
            .expect("the fixture has an active login")
            .id
    });
    let place = page.read_with(cx, |page, _| {
        page.view()
            .logins
            .into_iter()
            .find(|login| login.id == id)
            .expect("the selected login remains in the snapshot")
            .place_ids[0]
            .clone()
    });
    page.update(cx, |page, cx| {
        edit_snapshot(page, cx, |snapshot| {
            for place in &mut snapshot.places {
                place.live_sessions = 0;
            }
        })
    });
    press(cx, &format!("account-actions-{id}"));
    click(cx, "Park");
    until(cx, "park requested", |_| {
        !fixture.calls("accounts.park").is_empty()
    });
    assert_eq!(
        fixture.calls("accounts.park")[0]["params"]["placeId"],
        place
    );
    assert!(page.read_with(cx, |page, _| page.dialog().is_none()));
}

#[gpui::test]
fn a_login_active_in_codex_and_pi_has_a_park_action_for_each(cx: &mut TestAppContext) {
    use minicode_app_client::rules::accounts::PlaceAction;
    use minicode_connection::minicode_protocol::HarnessId;

    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::locator::start_locating);
    let (page, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        AccountsPage::new(fixture.machine.clone(), AccountProvider::Codex, cx)
    });
    cx.simulate_a11y_activation();
    until(cx, "Codex accounts loaded", |cx| {
        page.read(cx).f.snapshot.is_some()
    });
    page.update(cx, |page, cx| {
        edit_snapshot(page, cx, |snapshot| {
            let codex = snapshot
                .places
                .iter_mut()
                .find(|place| place.id == "default")
                .expect("the Codex fixture has a default place");
            codex.live_sessions = 1;
            let pi = AccountPlace {
                id: "@pi".into(),
                path: "/Users/demo/.pi/agent/auth.json".into(),
                harness: HarnessId::new("pi"),
                label: "pi".into(),
                native: false,
                spawnable: false,
                ..codex.clone()
            };
            snapshot.places.push(pi);
            snapshot
                .accounts
                .iter_mut()
                .find(|account| account.id == "codex-demo")
                .expect("the Codex fixture has an active login")
                .place_ids
                .push("@pi".into());
        })
    });

    for (label, place_id) in [("Park from Codex", "default"), ("Park from Pi", "@pi")] {
        press(cx, "account-actions-codex-demo");
        click(cx, label);
        assert!(page.read_with(cx, |page, _| matches!(
            page.dialog(),
            Some(Dialog::Place(draft)) if draft.action == PlaceAction::Park && draft.to == place_id
        )));
        press(cx, "account-cancel");
    }
    assert!(fixture.calls("accounts.park").is_empty());
}

#[gpui::test]
fn forget_is_direct_for_parked_logins_and_disabled_for_active_logins(cx: &mut TestAppContext) {
    let (fixture, page, cx) = mount(cx);
    let active = page.read_with(cx, |page, _| {
        page.view()
            .logins
            .into_iter()
            .find(|login| !login.place_ids.is_empty())
            .expect("the fixture has an active login")
            .id
    });
    press(cx, &format!("account-actions-{active}"));
    let disabled = minicode_launch::testing::locate(
        cx,
        &minicode_ui::locator::Find::Label("Forget".into()),
        Some(minicode_ui::locator::Target::Surface),
    )
    .expect("active Forget is visible");
    cx.simulate_click(disabled.bounds.center(), gpui::Modifiers::none());
    assert!(fixture.calls("accounts.forget").is_empty());
    cx.simulate_keystrokes("escape");
    press(cx, "account-actions-parked");
    click(cx, "Forget");
    until(cx, "forget requested", |_| {
        !fixture.calls("accounts.forget").is_empty()
    });
    assert_eq!(
        fixture.calls("accounts.forget")[0]["params"]["accountId"],
        "parked"
    );
    assert!(page.read_with(cx, |page, _| page.dialog().is_none()));
}

#[gpui::test]
fn running_chats_offer_stop_or_keep_and_send_the_chosen_policy(cx: &mut TestAppContext) {
    let (fixture, page, cx) = mount(cx);
    page.update(cx, |page, cx| {
        edit_snapshot(page, cx, |snapshot| {
            snapshot
                .accounts
                .iter_mut()
                .find(|account| account.id == "parked")
                .expect("the fixture has a parked login")
                .kind = AccountKind::Token;
            for place in &mut snapshot.places {
                place.live_sessions = 2;
            }
        })
    });
    press(cx, "account-actions-parked");
    click(cx, "Activate");
    press(cx, "account-destination-default");
    click(cx, "Keep running");
    click(cx, "Stop them");
    click(cx, "Keep running");
    press(cx, "account-confirm");
    until(cx, "activation requested", |_| {
        !fixture.calls("accounts.activate").is_empty()
    });
    let call = &fixture.calls("accounts.activate")[0];
    assert_eq!(call["params"]["keepRunning"], true);
    assert_eq!(call["params"]["force"], false);
}
