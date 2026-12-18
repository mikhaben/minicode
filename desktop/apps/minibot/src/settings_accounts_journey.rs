use std::time::Instant;

use gpui::{Entity, TestAppContext, VisualTestContext};
use minibot_native::accounts::Accounts;
use minibot_native::settings::Page;
use minicode_connection::minicode_protocol::accounts::{UsageFailureReason, UsageResult};

use super::SettingsHost;
use super::journeys::{WAIT, settings_on};

fn accounts_of(host: &Entity<SettingsHost>, cx: &mut VisualTestContext) -> Entity<Accounts> {
    host.read_with(cx, |host, cx| {
        host.screen
            .as_ref()
            .expect("screen")
            .read(cx)
            .accounts
            .clone()
    })
}

fn wait_for(cx: &mut VisualTestContext, what: &str, done: impl Fn(&mut VisualTestContext) -> bool) {
    let started = Instant::now();
    while !done(cx) {
        assert!(started.elapsed() < WAIT, "{what}");
        cx.run_until_parked();
        std::thread::yield_now();
    }
}

fn signed_out(accounts: &Entity<Accounts>, cx: &mut VisualTestContext) -> bool {
    accounts.read_with(cx, |accounts, _| {
        accounts
            .f
            .usage
            .get("antigravity:default")
            .and_then(|report| report.failure.as_ref())
            .is_some_and(|failure| failure.reason == UsageFailureReason::NotSignedIn)
    })
}

#[gpui::test]
fn the_antigravity_card_shows_its_usage_read_without_asking(cx: &mut TestAppContext) {
    let (host, cx, _held) = settings_on(cx, Page::Accounts);
    let accounts = accounts_of(&host, cx);
    wait_for(
        cx,
        "the antigravity usage read never reached the card",
        |cx| {
            accounts.read_with(cx, |accounts, _| {
                accounts.f.usage.contains_key("antigravity:default")
            })
        },
    );
}

#[gpui::test]
fn the_accounts_refresh_rereads_antigravity_usage_when_pressed(cx: &mut TestAppContext) {
    let (host, cx, _held) = settings_on(cx, Page::Accounts);
    let accounts = accounts_of(&host, cx);
    wait_for(
        cx,
        "the antigravity usage read never reached the card",
        |cx| {
            accounts.read_with(cx, |accounts, _| {
                accounts.f.usage.contains_key("antigravity:default")
            })
        },
    );
    let stored: UsageResult =
        serde_json::from_value(serde_json::json!({"kind": "fetch", "usage": {
            "windows": [], "resets": [],
            "failure": {"reason": "notSignedIn", "message": "Google not signed in"}
        }}))
        .expect("a signed-out read");
    accounts.update(cx, |accounts, cx| {
        accounts.session.update(cx, |session, cx| {
            session
                .store_mut()
                .receive_usage("antigravity:default", Some(stored));
            cx.notify();
        })
    });
    for _ in 0..20 {
        cx.run_until_parked();
        std::thread::yield_now();
    }
    assert!(
        signed_out(&accounts, cx),
        "nothing rereads usage without a press"
    );
    accounts.update(cx, |accounts, cx| {
        accounts
            .session
            .update(cx, |session, cx| session.refresh(cx))
    });
    wait_for(
        cx,
        "the pressed refresh never reread antigravity usage",
        |cx| !signed_out(&accounts, cx),
    );
}
