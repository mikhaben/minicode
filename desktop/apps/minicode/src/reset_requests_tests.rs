use std::cell::RefCell;
use std::rc::Rc;

use super::*;
use crate::device::DeviceSettings;
use crate::settings::flow_tests::{Fixture, until};
use gpui::{AppContext, TestAppContext};
use minicode_app_client::accounts::ResetIntent;
use minicode_connection::accounts::{
    AccountsSession, ReadCursor, ResetLedger, Scope, uncertain_text,
};
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_protocol::Method;
use minicode_connection::minicode_protocol::accounts::{
    AccountProvider, UsageConsumeResetCredit, UsageReport, UsageSource,
};

fn intent(provider: AccountProvider, place: &str, credit: &str, key: &str) -> ResetIntent {
    ResetIntent {
        provider,
        account: "synthetic-login".into(),
        place_id: place.into(),
        credit: credit.into(),
        identity: "identity".into(),
        key: key.into(),
    }
}

fn codex(place: &str, credit: &str, key: &str) -> ResetIntent {
    intent(AccountProvider::Codex, place, credit, key)
}

fn place(provider: AccountProvider, place_id: &str) -> UsageSource {
    UsageSource::Place {
        provider,
        place_id: place_id.into(),
    }
}

fn good_read(fetched_at: i64) -> UsageReport {
    serde_json::from_value(serde_json::json!({"windows":[],"resets":[],"fetchedAt":fetched_at}))
        .expect("valid synthetic fixture")
}

fn device(root: &std::path::Path) -> PreferencesStore {
    Rc::new(RefCell::new(DeviceSettings::load(root)))
}

fn ledger(store: &PreferencesStore, machine: &str) -> ResetLedger {
    let machine = if machine.is_empty() {
        MachineId::local()
    } else {
        MachineId(machine.into())
    };
    ResetLedger::new(Box::new(DeviceLedger(Some(store.clone()))), &machine)
}

fn saved(cx: &App) -> String {
    cx.global::<crate::settings::runtime::SettingsRuntime>()
        .store
        .borrow()
        .get(KEY)
        .unwrap_or("{}")
        .to_owned()
}

fn session(fixture: &Fixture, cx: &mut TestAppContext) -> gpui::Entity<AccountsSession> {
    let machine = fixture.machine.clone();
    cx.new(|cx| {
        let ledger = DeviceLedger::of(cx);
        AccountsSession::new(
            machine.machines.clone(),
            machine.id.clone(),
            Scope::Source(place(AccountProvider::Codex, "default")),
            crate::settings::accounts::WORDING,
            ledger,
            cx,
        )
    })
}

#[test]
fn only_a_good_fresh_read_of_the_same_codex_place_unblocks_uncertainty() {
    let root = tempfile::tempdir().expect("isolated reset cache");
    let store = device(root.path());
    let local = ledger(&store, "");
    let one = codex("default", "credit", "one");
    local.begin(&one).expect("valid synthetic fixture");
    local
        .settle(&one, "one", true)
        .expect("valid synthetic fixture");
    let mut cursor = ReadCursor::default();
    let mut report = good_read(10);
    for source in [
        place(AccountProvider::Codex, "default"),
        place(AccountProvider::Claude, "default"),
        UsageSource::Pool {
            provider: AccountProvider::Codex,
            account_id: "default".into(),
        },
    ] {
        if cursor.changed(&report) {
            local
                .read_usage(&source, &report)
                .expect("valid synthetic fixture");
        }
    }
    assert!(local.begin(&codex("default", "credit", "two")).is_err());
    report.fetched_at = Some(11);
    assert!(cursor.changed(&report));
    local
        .read_usage(&place(AccountProvider::Codex, "default"), &report)
        .expect("valid synthetic fixture");
    assert_eq!(
        local
            .begin(&codex("default", "credit", "two"))
            .expect("valid synthetic fixture"),
        "two"
    );
}

#[gpui::test]
fn a_server_uncertain_refusal_blocks_until_an_explicit_usage_refresh(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    fixture.faults().send(serde_json::json!({"action":"fail", "method":UsageConsumeResetCredit::NAME,
        "error":{"code":"conflict","message":"The spend may have completed", "retryable":false,"uncertain":true}}));
    let usage = session(&fixture, cx);
    until(cx, "the machine is online", |cx| usage.read(cx).online());
    usage.update(cx, |usage, cx| {
        usage.use_reset(codex("default", "credit", "one"), cx)
    });
    until(cx, "server uncertainty saved", |cx| {
        saved(cx).contains("\"uncertain:one\"")
    });
    usage.update(cx, |usage, cx| usage.refresh(cx));
    until(cx, "explicit fresh usage clears uncertainty", |cx| {
        saved(cx) == "{}"
    });
}

#[gpui::test]
fn a_lost_reset_reply_is_persistently_blocked_even_when_its_view_was_closed(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    let faults = fixture.faults();
    faults.send(serde_json::json!({"action":"hold", "method":UsageConsumeResetCredit::NAME}));
    let usage = session(&fixture, cx);
    until(cx, "the machine is online", |cx| usage.read(cx).online());
    usage.update(cx, |usage, cx| {
        usage.use_reset(codex("default", "credit", "one"), cx)
    });
    until(cx, "credit request is sent", |_| {
        !fixture.calls(UsageConsumeResetCredit::NAME).is_empty()
    });
    drop(usage);
    faults.drop_link();
    until(cx, "lost reply persisted despite disposed caller", |cx| {
        saved(cx).contains("\"uncertain:one\"")
    });
    cx.update(|cx| {
        let runtime = cx.global::<crate::settings::runtime::SettingsRuntime>();
        assert_eq!(
            ledger(&runtime.store, "")
                .begin(&codex("default", "credit", "two"))
                .expect_err("synthetic operation is refused"),
            uncertain_text(AccountProvider::Codex)
        );
    });
    faults.release_link();
}

#[test]
fn one_reset_intent_survives_dialogs_and_restarts_but_not_other_machines_places_or_credits() {
    let root = tempfile::tempdir().expect("isolated reset cache");
    let store = device(root.path());
    assert_eq!(
        ledger(&store, "")
            .begin(&codex("default", "credit", "one"))
            .expect("valid synthetic fixture"),
        "one"
    );
    let store = device(root.path());
    let local = ledger(&store, "");
    assert_eq!(
        local
            .begin(&codex("default", "credit", "two"))
            .expect("valid synthetic fixture"),
        "one"
    );
    for (machine, place, credit, key) in [
        ("peer", "default", "credit", "remote"),
        ("", "other", "credit", "place"),
        ("", "default", "other", "credit"),
    ] {
        assert_eq!(
            ledger(&store, machine)
                .begin(&codex(place, credit, key))
                .expect("valid synthetic fixture"),
            key
        );
    }
    local
        .settle(&codex("default", "credit", ""), "obsolete", false)
        .expect("valid synthetic fixture");
    assert_eq!(
        local
            .begin(&codex("default", "credit", "three"))
            .expect("valid synthetic fixture"),
        "one"
    );
    local
        .settle(&codex("default", "credit", ""), "one", false)
        .expect("valid synthetic fixture");
    assert_eq!(
        local
            .begin(&codex("default", "credit", "three"))
            .expect("valid synthetic fixture"),
        "three"
    );
}

#[test]
fn an_uncertain_spend_stays_blocked_across_restart_until_that_machine_and_place_are_read() {
    let root = tempfile::tempdir().expect("isolated uncertainty");
    let store = device(root.path());
    let peer = ledger(&store, "peer");
    peer.begin(&codex("default", "credit", "one"))
        .expect("valid synthetic fixture");
    peer.settle(&codex("default", "credit", ""), "one", true)
        .expect("valid synthetic fixture");
    let store = device(root.path());
    let peer = ledger(&store, "peer");
    assert_eq!(
        peer.begin(&codex("default", "credit", "two"))
            .expect_err("synthetic operation is refused"),
        uncertain_text(AccountProvider::Codex)
    );
    ledger(&store, "")
        .read_usage(&place(AccountProvider::Codex, "default"), &good_read(1))
        .expect("valid synthetic fixture");
    peer.read_usage(&place(AccountProvider::Codex, "other"), &good_read(1))
        .expect("valid synthetic fixture");
    assert!(peer.begin(&codex("default", "credit", "two")).is_err());
    peer.read_usage(&place(AccountProvider::Codex, "default"), &good_read(1))
        .expect("valid synthetic fixture");
    assert_eq!(
        peer.begin(&codex("default", "credit", "two"))
            .expect("valid synthetic fixture"),
        "two"
    );
}

#[test]
fn a_claude_and_a_codex_folder_with_the_same_id_keep_separate_reset_requests() {
    let root = tempfile::tempdir().expect("isolated reset cache");
    let store = device(root.path());
    let local = ledger(&store, "");
    let at = |provider, key: &str| intent(provider, "default", "grant", key);
    let read = |provider| local.read_usage(&place(provider, "default"), &good_read(1));
    local
        .begin(&at(AccountProvider::Claude, "one"))
        .expect("valid synthetic fixture");
    local
        .settle(&at(AccountProvider::Claude, ""), "one", true)
        .expect("valid synthetic fixture");
    assert_eq!(
        local
            .begin(&at(AccountProvider::Codex, "two"))
            .expect("valid synthetic fixture"),
        "two"
    );
    read(AccountProvider::Codex).expect("valid synthetic fixture");
    assert!(local.begin(&at(AccountProvider::Claude, "three")).is_err());
    read(AccountProvider::Claude).expect("valid synthetic fixture");
    assert_eq!(
        local
            .begin(&at(AccountProvider::Claude, "three"))
            .expect("valid synthetic fixture"),
        "three"
    );
    local
        .settle(&at(AccountProvider::Claude, ""), "three", true)
        .expect("valid synthetic fixture");
    local
        .begin(&at(AccountProvider::Codex, "four"))
        .expect("valid synthetic fixture");
    local
        .settle(&at(AccountProvider::Codex, ""), "two", true)
        .expect("valid synthetic fixture");
    assert_eq!(
        local
            .begin(&at(AccountProvider::Antigravity, "five"))
            .expect("a Google folder is kept apart from the Claude and Codex ones"),
        "five"
    );
}

#[test]
fn invalid_cache_or_failed_persistence_never_produces_an_intent() {
    let root = tempfile::tempdir().expect("isolated refusal");
    let store = device(root.path());
    let local = ledger(&store, "");
    for raw in ["[]", "{\"key\":\"\"}", "{\"key\":2}"] {
        store
            .borrow_mut()
            .set(KEY, raw)
            .expect("valid synthetic fixture");
        assert!(local.begin(&codex("default", "", "one")).is_err());
    }
    store
        .borrow_mut()
        .set(KEY, "{}")
        .expect("valid synthetic fixture");
    std::fs::remove_file(root.path().join(crate::device::FILE)).expect("valid synthetic fixture");
    std::fs::create_dir(root.path().join(crate::device::FILE)).expect("valid synthetic fixture");
    assert!(
        local
            .begin(&codex("default", "", "one"))
            .expect_err("synthetic operation is refused")
            .contains("Cannot save")
    );
}
