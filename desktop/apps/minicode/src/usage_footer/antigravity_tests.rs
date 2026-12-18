use super::tests::{session, show_google_usage};
use super::*;
use gpui::{AppContext, TestAppContext};
use serde_json::json;

#[gpui::test]
fn antigravity_usage_routes_through_the_google_place_and_shows_account_header(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let (footer, cx) = cx.add_window_view(|_, cx| UsageFooter::new(Rc::new(|_, _, _| {}), cx));
    footer.update(cx, |footer, cx| {
        show_google_usage(footer, cx);
        assert_eq!(
            footer.source,
            Some(UsageSource::Place {
                provider: AccountProvider::Antigravity,
                place_id: "default".into(),
            })
        );
        assert_eq!(footer.brand(), "Google");
        assert_eq!(footer.title(), "Antigravity");
        assert!(footer.shows_usage(0));
        cx.notify();
    });
    minicode_launch::testing::render_frame(cx);
    footer.update(cx, |footer, cx| {
        footer.open = true;
        cx.notify();
    });
    cx.simulate_a11y_activation();
    minicode_launch::testing::render_frame(cx);
    assert!(cx.debug_bounds("footer-cli-login").is_none());
    assert!(cx.debug_bounds("footer-cli-sign-out").is_none());
    cx.update(|window, _| {
        let tree = minicode_ui::a11y::Tree::read(window).expect("accessible usage popover");
        let controls = tree.controls();
        assert!(
            controls.iter().any(|control| control.role == "Button"
                && control.name == "Google User: open Accounts"),
            "active Google account title opens Accounts: {controls:?}"
        );
        assert!(
            !controls.iter().any(|control| control.name == "Google usage"
                || control.name == "Sign out"
                || control.name.contains("Signed in on this machine")),
            "popover shows account name instead of provider usage heading and never offers machine sign-out: {controls:?}"
        );
    });
}

#[gpui::test]
fn opencode_and_pi_usage_popovers_show_the_active_account_name_linking_to_accounts(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let (footer, cx) = cx.add_window_view(|_, cx| UsageFooter::new(Rc::new(|_, _, _| {}), cx));
    footer.update(cx, |footer, cx| {
        footer.session = Some(UsageTarget {
            session_id: "s-opencode".into(),
            harness: HarnessId::new("opencode"),
            model: "opencode:glm-5".into(),
        });
        footer.source = usage_source("opencode", "opencode:glm-5");
        footer.snapshot = Some(
            serde_json::from_value(json!({
                "manager": {"status": "managing"},
                "places": [{
                    "id": "default", "provider": "opencode", "path": "/Users/demo/.local/share/opencode",
                    "native": true, "liveSessions": 0, "harness": "opencode", "label": "opencode",
                    "spawnable": true, "login": {"accountId": "oc-1", "kind": "key"}
                }],
                "accounts": [{
                    "id": "oc-1", "provider": "opencode", "kind": "key", "identityKey": "key:oc-1",
                    "keyHint": "7f3a", "placeIds": ["default"], "pooled": true, "status": "ok", "createdAt": 0
                }]
            }))
            .expect("synthetic OpenCode snapshot"),
        );
        footer.labels.insert("account:oc-1".into(), "Work Go".into());
        footer.report = Some(
            serde_json::from_value(json!({
                "windows": [{"kind":"weekly", "label":"Weekly", "usedPercent":12, "windowMinutes":10080}],
                "resets": []
            }))
            .expect("synthetic OpenCode usage"),
        );
        footer.open = true;
        cx.notify();
    });
    cx.simulate_a11y_activation();
    minicode_launch::testing::render_frame(cx);
    cx.update(|window, _| {
        let controls = minicode_ui::a11y::Tree::read(window)
            .expect("accessible OpenCode usage popover")
            .controls();
        assert!(
            controls.iter().any(|control| control.role == "Button"
                && control.name == "Work Go: open Accounts"),
            "OpenCode popover heads with the named active login: {controls:?}"
        );
    });

    footer.update(cx, |footer, cx| {
        footer.session = Some(UsageTarget {
            session_id: "s-pi".into(),
            harness: HarnessId::new("pi"),
            model: "pi:anthropic/claude-sonnet-5".into(),
        });
        footer.source = usage_source("pi", "pi:anthropic/claude-sonnet-5");
        footer.snapshot = Some(
            serde_json::from_value(json!({
                "manager": {"status": "managing"},
                "places": [{
                    "id": "@pi", "provider": "claude", "path": "/Users/demo/.pi/agent/auth.json",
                    "native": false, "liveSessions": 0, "harness": "pi", "label": "pi",
                    "spawnable": false, "login": {"accountId": "pi-1", "kind": "oauth"}
                }],
                "accounts": [{
                    "id": "pi-1", "provider": "claude", "kind": "oauth", "identityKey": "claude/pi",
                    "identity": {"name": "Ada Pi", "email": "ada@example.com"},
                    "placeIds": ["@pi"], "pooled": true, "status": "ok", "createdAt": 0
                }]
            }))
            .expect("synthetic Pi snapshot"),
        );
        footer.labels.clear();
        footer.report = Some(
            serde_json::from_value(json!({
                "windows": [{"kind":"weekly", "label":"Weekly", "usedPercent":25, "windowMinutes":10080}],
                "resets": []
            }))
            .expect("synthetic Pi usage"),
        );
        footer.open = true;
        cx.notify();
    });
    cx.simulate_a11y_activation();
    minicode_launch::testing::render_frame(cx);
    cx.update(|window, _| {
        let controls = minicode_ui::a11y::Tree::read(window)
            .expect("accessible Pi usage popover")
            .controls();
        assert!(
            controls
                .iter()
                .any(|control| control.role == "Button" && control.name == "Ada Pi: open Accounts"),
            "Pi popover resolves the @pi place login: {controls:?}"
        );
    });
}

#[test]
fn antigravity_compact_window_labels_match_claude_and_never_double_limit() {
    let windows: Vec<LimitWindow> = serde_json::from_value(json!([
        {"kind":"session", "label":"5-hour", "usedPercent":20, "windowMinutes":300},
        {"kind":"weekly", "label":"Weekly", "usedPercent":40, "windowMinutes":10080},
        {"kind":"modelWeekly", "model":"Argon", "label":"Argon", "usedPercent":10, "windowMinutes":10080}
    ]))
    .expect("synthetic Google windows");
    assert_eq!(
        super::view::compact_window_labels(&windows, Some(AccountProvider::Antigravity)),
        ["S", "W", "Argon W"]
    );
    assert_eq!(super::view::window_heading("5-hour"), "5-hour limit");
    assert_eq!(super::view::window_heading("Weekly"), "Weekly limit");
    assert_eq!(
        super::view::window_heading("Gemini Models · Weekly Limit"),
        "Gemini Models · Weekly Limit"
    );
    assert_eq!(
        super::view::window_heading("Five hour limit "),
        "Five hour limit"
    );
}

#[gpui::test]
fn a_long_window_label_truncates_inside_the_usage_card_without_pushing_the_percent_out(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    const LONG_LABEL: &str = "Gemini Models · Weekly Limit Remaining With A Very Long Window Label";
    const LONG_SELECTOR: &str =
        "footer-usage-value-Gemini Models · Weekly Limit Remaining With A Very Long Window Label";
    let (footer, cx) = cx.add_window_view(|_, cx| UsageFooter::new(Rc::new(|_, _, _| {}), cx));
    footer.update(cx, |footer, cx| {
        show_google_usage(footer, cx);
        footer.report = Some(
            serde_json::from_value(json!({
                "windows": [
                    {"kind":"weekly", "label": LONG_LABEL, "usedPercent":5, "windowMinutes":10080}
                ],
                "resets":[],
                "identityKey":"synthetic-google"
            }))
            .expect("long window report"),
        );
        cx.notify();
    });
    minicode_launch::testing::render_frame(cx);
    footer.update(cx, |footer, cx| {
        footer.open = true;
        cx.notify();
    });
    minicode_launch::testing::render_frame(cx);
    let card = cx
        .debug_bounds("provider-usage-card")
        .expect("usage popover card");
    let value = cx
        .debug_bounds(LONG_SELECTOR)
        .expect("window percentage value");
    assert!(
        value.right() <= card.right(),
        "percentage {value:?} stays inside card {card:?}"
    );
}

#[gpui::test]
fn antigravity_not_signed_in_triggers_standard_auth_panel(cx: &mut TestAppContext) {
    let footer = cx.new(|cx| UsageFooter::new(Rc::new(|_, _, _| {}), cx));
    footer.update(cx, |footer, _| {
        let mut agy = session();
        agy.harness = HarnessId::new("antigravity");
        footer.session = Some(UsageTarget::of(&agy));
        footer.source = usage_source("antigravity", "antigravity:gemini-4-neon");
        footer.report = Some(
            serde_json::from_value(json!({
                "windows": [],
                "resets": [],
                "failure": {"reason": "notSignedIn", "message": "Sign in to Google"}
            }))
            .expect("signed-out Google read"),
        );
        assert!(footer.needs_auth());
        assert!(footer.shows_usage(0));
        assert_eq!(footer.chip_label(), "not connected");
    });
}
