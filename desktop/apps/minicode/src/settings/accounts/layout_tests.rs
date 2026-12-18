use crate::settings::accounts::test_support::edit_snapshot;
use crate::settings::accounts::*;
use gpui::{Bounds, Pixels, TestAppContext, VisualTestContext, px, size};
use minicode_app_client::rules::accounts as rules;
use minicode_connection::machines::{MachineId, Machines};
use serde_json::json;

fn seed(
    page: &mut AccountsPage,
    meters: usize,
    neighbour_resets: Option<usize>,
    cx: &mut Context<AccountsPage>,
) {
    seed_resets(page, meters, 0, neighbour_resets, cx);
}

fn seed_accounts(
    page: &mut AccountsPage,
    snapshot: serde_json::Value,
    usage: Vec<(String, serde_json::Value)>,
    cx: &mut Context<AccountsPage>,
) {
    let provider = page.provider;
    page.session.update(cx, |session, cx| {
        session.stop_following();
        let store = session.store_mut();
        store.snapshots.insert(
            provider,
            serde_json::from_value(snapshot).expect("synthetic accounts"),
        );
        for (key, report) in usage {
            store.usage.insert(
                key,
                serde_json::from_value(report).expect("synthetic usage"),
            );
        }
        cx.notify();
    });
}

fn seed_resets(
    page: &mut AccountsPage,
    meters: usize,
    own_resets: usize,
    neighbour_resets: Option<usize>,
    cx: &mut Context<AccountsPage>,
) {
    let ids = if neighbour_resets.is_some() {
        vec!["a", "b"]
    } else {
        vec!["a"]
    };
    let snapshot = json!({
        "places": [], "manager": {"status": "managing"},
        "accounts": ids.iter().map(|id| json!({
            "id":id, "provider":"claude", "kind":"oauth", "identityKey":id,
            "placeIds":[], "createdAt":0, "pooled":true, "status":"ok"
        })).collect::<Vec<_>>()
    });
    let usage = ids
        .iter()
        .map(|id| {
            let source = rules::login_usage_source(
                rules::LoginProvider::Claude,
                id,
                &rules::UsageSlot::Pool,
            );
            (rules::usage_source_key(&source), json!({
                "windows": (0..meters).map(|index| json!({
                    "kind":"weekly", "label":format!("{id}-{index}"), "usedPercent":42., "windowMinutes":10080
                })).collect::<Vec<_>>(),
                "resets": (0..if *id == "b" { neighbour_resets.unwrap_or(0) } else { own_resets }).map(|index| json!({
                    "id":format!("grant-{index}"), "title":format!("Synthetic reset {index}")
                })).collect::<Vec<_>>()
            }))
        })
        .collect();
    seed_accounts(page, snapshot, usage, cx);
}

fn seed_states(
    page: &mut AccountsPage,
    provider: rules::LoginProvider,
    states: Vec<(&str, serde_json::Value)>,
    cx: &mut Context<AccountsPage>,
) {
    let accounts: Vec<_> = states
        .iter()
        .map(|(id, _)| {
            json!({
                "id":id, "provider":provider.account_provider(), "kind":"oauth",
                "identityKey":id, "placeIds":[], "createdAt":0, "pooled":true, "status":"ok"
            })
        })
        .collect();
    let snapshot = json!({
        "places": [], "manager": {"status": "managing"}, "accounts": accounts,
    });
    let usage = states
        .into_iter()
        .map(|(id, mut report)| {
            report["identityKey"] = json!(id);
            let source = rules::login_usage_source(provider, id, &rules::UsageSlot::Pool);
            (rules::usage_source_key(&source), report)
        })
        .collect();
    seed_accounts(page, snapshot, usage, cx);
}

fn seed_billing_states(page: &mut AccountsPage, cx: &mut Context<AccountsPage>) {
    let now = jiff::Timestamp::now().as_millisecond();
    seed_states(
        page,
        rules::LoginProvider::Claude,
        vec![
            (
                "paused",
                json!({"windows": [], "resets": [], "fetchedAt": now,
                    "failure": {"reason": "subscriptionPaused",
                        "message": "Subscription paused until its unpaid invoice is paid"}}),
            ),
            (
                "stale",
                json!({"windows": [{"kind":"session", "label":"5-hour", "usedPercent":0.,
                        "windowMinutes":300}],
                    "resets": [], "fetchedAt": now - (8 * 60 + 32) * 60_000,
                    "retryAt": now + 47 * 60_000,
                    "failure": {"reason": "providerError",
                        "message": "Claude usage request failed (429)"}}),
            ),
        ],
        cx,
    );
}

fn seed_codex_account_states(page: &mut AccountsPage, cx: &mut Context<AccountsPage>) {
    let now = jiff::Timestamp::now().as_millisecond();
    let weekly = json!([{"kind":"weekly", "label":"Weekly", "usedPercent":40.,
        "windowMinutes":10080}]);
    seed_states(
        page,
        rules::LoginProvider::Codex,
        vec![
            (
                "credits",
                json!({"windows": [], "resets": [],
                    "failure": {"reason": "creditsExhausted",
                        "message": "Your workspace is out of credits. Add credits to continue."}}),
            ),
            (
                "plan",
                json!({"windows": [], "resets": [],
                    "failure": {"reason": "noSubscription",
                        "message": "Your ChatGPT plan doesn't include Codex. Upgrade to Plus to use it."}}),
            ),
            (
                "refused",
                json!({"windows": weekly, "resets": [], "fetchedAt": now - 20 * 60_000,
                    "retryAt": now + 4 * 60_000,
                    "failure": {"reason": "signInExpired",
                        "message": "Codex refused the current access token (401 token_expired)"}}),
            ),
        ],
        cx,
    );
}

fn mount(
    cx: &mut TestAppContext,
    meters: usize,
    resets: Option<usize>,
) -> (
    tokio::runtime::Runtime,
    Entity<AccountsPage>,
    &mut VisualTestContext,
) {
    let runtime = minicode_connection::runtime().expect("synthetic runtime");
    let machines =
        cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
    cx.update(|cx| {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let (page, cx) = cx.add_window_view(|_, cx| {
        let mut page = AccountsPage::new(
            Machine {
                machines,
                id: MachineId::local(),
            },
            AccountProvider::Claude,
            cx,
        );
        seed(&mut page, meters, resets, cx);
        page
    });
    cx.simulate_resize(size(px(1100.), px(800.)));
    cx.update(|window, cx| window.bounds_changed(cx));
    minicode_launch::testing::render_frame(cx);
    (runtime, page, cx)
}

fn meter(cx: &mut VisualTestContext, index: usize) -> Bounds<Pixels> {
    cx.debug_bounds(
        [
            "account-meter-a-0",
            "account-meter-a-1",
            "account-meter-a-2",
        ][index],
    )
    .expect("meter rendered")
}

#[gpui::test]
fn a_shorter_login_stacks_meters_without_growing_its_taller_neighbour(cx: &mut TestAppContext) {
    let (_runtime, page, cx) = mount(cx, 2, Some(4));
    let first = meter(cx, 0);
    let second = meter(cx, 1);
    assert!(second.top() >= first.bottom(), "{first:?} {second:?}");
    assert_eq!(first.size.width, second.size.width);
    let short = cx.debug_bounds("login-card-a").expect("short card");
    let tall = cx.debug_bounds("login-card-b").expect("tall card");
    assert_eq!(
        first.right(),
        short.right() - (first.left() - short.left()),
        "stacked meters fill the card's content width"
    );
    assert_eq!(short.size.height, tall.size.height);
    assert_eq!(short.top(), tall.top());
    page.update(cx, |page, cx| {
        edit_snapshot(page, cx, |snapshot| {
            snapshot.accounts.retain(|account| account.id == "b")
        })
    });
    minicode_launch::testing::render_frame(cx);
    let alone = cx.debug_bounds("login-card-b").expect("neighbour alone");
    assert_eq!(
        tall.size.height, alone.size.height,
        "stacking cannot enlarge the row"
    );
}

#[gpui::test]
fn a_stretched_card_keeps_its_resets_under_its_meters_and_the_spare_height_below(
    cx: &mut TestAppContext,
) {
    let (_runtime, page, cx) = mount(cx, 2, Some(8));
    page.update(cx, |page, cx| {
        seed_resets(page, 2, 1, Some(8), cx);
    });
    minicode_launch::testing::render_frame(cx);
    let meters = meter(cx, 0).union(&meter(cx, 1));
    let resets = cx
        .debug_bounds("login-resets-a")
        .expect("the short card's resets");
    let card = cx.debug_bounds("login-card-a").expect("short card");
    let tall = cx.debug_bounds("login-card-b").expect("tall card");
    assert_eq!(
        card.size.height, tall.size.height,
        "the row stretches the card"
    );
    assert_eq!(
        resets.top() - meters.bottom(),
        px(crate::settings::accounts::details::CARD_GAP),
        "the resets follow the meters"
    );
    assert!(
        card.bottom() - resets.bottom() > px(14.),
        "the spare height sits below the resets: {resets:?} in {card:?}"
    );
}

#[gpui::test]
fn three_login_meters_use_two_columns_and_a_full_width_last_row(cx: &mut TestAppContext) {
    let (_runtime, _page, cx) = mount(cx, 3, Some(0));
    let first = meter(cx, 0);
    let second = meter(cx, 1);
    let last = meter(cx, 2);
    assert_eq!(first.top(), second.top());
    assert!(last.top() >= first.bottom(), "{first:?} {last:?}");
    assert_eq!(last.left(), first.left());
    assert_eq!(last.right(), second.right());
}

#[gpui::test]
fn a_lone_login_keeps_two_meters_on_one_row(cx: &mut TestAppContext) {
    let (_runtime, _page, cx) = mount(cx, 2, None);
    let first = meter(cx, 0);
    let second = meter(cx, 1);
    assert_eq!(first.top(), second.top());
    assert!(second.left() >= first.right());
}

#[gpui::test]
fn a_paused_and_a_long_failed_login_show_their_state_instead_of_meters(cx: &mut TestAppContext) {
    let (_runtime, page, cx) = mount(cx, 0, None);
    page.update(cx, |page, cx| {
        seed_billing_states(page, cx);
    });
    minicode_launch::testing::render_frame(cx);
    assert!(cx.debug_bounds("login-account-blocked").is_some());
    assert!(cx.debug_bounds("login-usage-stale").is_some());
    assert!(
        cx.debug_bounds("account-meter-5-hour").is_none(),
        "hours-old numbers never draw as live bars"
    );
}

#[gpui::test]
fn a_codex_login_out_of_credits_or_plan_shows_its_state_and_action_instead_of_meters(
    cx: &mut TestAppContext,
) {
    let (_runtime, page, cx) = mount(cx, 0, None);
    page.update(cx, |page, cx| {
        page.provider = AccountProvider::Codex;
        seed_codex_account_states(page, cx);
    });
    minicode_launch::testing::render_frame(cx);
    assert!(cx.debug_bounds("account-action-credits").is_some());
    assert!(cx.debug_bounds("account-action-plan").is_some());
    assert!(
        cx.debug_bounds("account-action-refused").is_none(),
        "a refused token has no account page to open"
    );
}

#[test]
#[ignore = "off-screen synthetic account cards; PANEL_LAYOUT_CAPTURE_OUT names the output directory"]
fn capture_account_meter_layouts() {
    use crate::settings::remaining::kit_captures::capture_window;
    let out = std::path::PathBuf::from(
        std::env::var("PANEL_LAYOUT_CAPTURE_OUT").expect("output directory"),
    );
    std::fs::create_dir_all(&out).expect("capture directory");
    for (name, meters, resets) in [
        ("accounts-spare-height", 2, Some(4)),
        ("accounts-three-meters", 3, Some(0)),
        ("accounts-lone", 2, None),
        ("accounts-paused-and-stale", 0, None),
        ("accounts-codex-blocked", 0, Some(0)),
    ] {
        let provider = if name == "accounts-codex-blocked" {
            AccountProvider::Codex
        } else {
            AccountProvider::Claude
        };
        let (mut capture, page, _root, _server, _runtime) =
            capture_window(move |machine, cx| AccountsPage::new(machine, provider, cx));
        capture
            .until("connected accounts", |app| {
                app.update(|cx| page.read(cx).f.snapshot.is_some())
            })
            .expect("account snapshot");
        capture.app().update(|cx| {
            page.update(cx, |page, cx| {
                if provider == AccountProvider::Codex {
                    seed_codex_account_states(page, cx);
                } else if meters == 0 {
                    seed_billing_states(page, cx);
                } else {
                    seed(page, meters, resets, cx);
                }
            })
        });
        capture.settle(name);
        capture.save_png(&out.join(format!("{name}.png")));
    }
}
