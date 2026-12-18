use super::*;
use gpui::{Render, TestAppContext, Window};
use minicode_app_client::rules::accounts::{FailedRead, LoginUsage};
use minicode_connection::minicode_protocol::accounts::{
    AccountStatus, LimitWindow, UsageFailureReason,
};

const NOW: i64 = 1_791_000_000_000;
const HOUR: i64 = 3_600_000;

struct Card(LoginView);

impl Render for Card {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        status(&self.0, "claude", NOW, minicode_ui::minibot_tokens(cx))
    }
}

fn login(usage: LoginUsage) -> LoginView {
    LoginView {
        id: "personal".into(),
        place_ids: vec!["default".into()],
        status: AccountStatus::Ok,
        kind: minicode_app_client::rules::accounts::LoginKind::Oauth,
        identity: None,
        label: None,
        expires_at: None,
        key_hint: None,
        usage,
        resets: Vec::new(),
    }
}

fn drawn(cx: &mut TestAppContext, usage: LoginUsage) -> &mut gpui::VisualTestContext {
    cx.update(|cx| {
        cx.set_global(minicode_theme::minibot_tokens(
            minicode_theme::MiniMode::Night,
        ))
    });
    let (_, cx) = cx.add_window_view(|_, _| Card(login(usage)));
    cx.run_until_parked();
    cx
}

fn window(used_percent: f64) -> LimitWindow {
    serde_json::from_value(serde_json::json!({
        "kind": "session", "label": "5-hour", "usedPercent": used_percent,
        "windowMinutes": 300, "resetsAt": NOW + HOUR,
    }))
    .expect("a synthetic usage window")
}

#[gpui::test]
fn a_blocked_login_shows_its_reason_and_its_one_action_without_meters(cx: &mut TestAppContext) {
    let cx = drawn(
        cx,
        LoginUsage::Blocked {
            message: "Subscription paused until its unpaid invoice is paid".into(),
            reason: UsageFailureReason::SubscriptionPaused,
        },
    );
    let message = cx
        .debug_bounds("login-account-blocked")
        .expect("the blocked reason is drawn");
    let action = cx
        .debug_bounds("account-action-personal")
        .expect("a paused Claude subscription offers its action");
    assert!(
        action.size.width < message.size.width,
        "the action is a button sized to its label, not a full-width menu row"
    );
    assert!(cx.debug_bounds("usage-personal-0").is_none());
    cx.simulate_click(action.center(), gpui::Modifiers::none());
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://claude.ai/settings/billing")
    );
}

#[gpui::test]
fn a_stale_read_shows_its_dated_warning_instead_of_meters(cx: &mut TestAppContext) {
    let stale = drawn(
        cx,
        LoginUsage::Windows {
            windows: vec![window(40.)],
            failed_read: Some(FailedRead {
                error: "Claude did not answer".into(),
                read_at: Some(NOW - 6 * HOUR),
                retry_at: None,
            }),
        },
    );
    assert!(stale.debug_bounds("login-usage-stale").is_some());
    assert!(
        stale.debug_bounds("usage-personal-0").is_none(),
        "a 6-hour-old read draws no bars"
    );
}

#[gpui::test]
fn a_recent_failed_read_keeps_its_meters(cx: &mut TestAppContext) {
    let recent = drawn(
        cx,
        LoginUsage::Windows {
            windows: vec![window(40.)],
            failed_read: Some(FailedRead {
                error: "Claude did not answer".into(),
                read_at: Some(NOW - HOUR),
                retry_at: None,
            }),
        },
    );
    assert!(recent.debug_bounds("login-usage-stale").is_none());
    assert!(recent.debug_bounds("usage-personal-0").is_some());
}

struct CapturedCard;

impl Render for CapturedCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = minicode_ui::minibot_tokens(cx);
        div()
            .size_full()
            .p_6()
            .bg(look.panel)
            .font_family(look.font_ui)
            .child(
                div()
                    .w(px(420.))
                    .p_4()
                    .bg(look.surface)
                    .rounded(look.r_lg)
                    .child(status(
                        &login(LoginUsage::Blocked {
                            message:
                                "Claude refused this login, usually because a payment is past due"
                                    .into(),
                            reason: UsageFailureReason::SubscriptionPaused,
                        }),
                        "claude",
                        NOW,
                        look,
                    )),
            )
    }
}

#[test]
#[ignore = "off-screen frames of a blocked MiniBot login card in Night and Day; set VISUALS_CAPTURE_OUT to a scratch directory"]
fn capture_a_blocked_login_card_in_night_and_day() {
    let out =
        std::path::PathBuf::from(std::env::var("VISUALS_CAPTURE_OUT").expect("capture output"));
    std::fs::create_dir_all(&out).expect("the proof directory");
    for (mode, name, appearance) in [
        (
            minicode_theme::MiniMode::Night,
            "night",
            gpui::WindowAppearance::Dark,
        ),
        (
            minicode_theme::MiniMode::Day,
            "day",
            gpui::WindowAppearance::Light,
        ),
    ] {
        let mut capture = minicode_launch::headless::Capture::new(crate::mascot::MiniAssets);
        capture.app().update(|cx| {
            cx.text_system()
                .add_fonts(vec![
                    std::borrow::Cow::Borrowed(
                        include_bytes!("../../assets/fonts/inter/inter-latin-opsz-normal.ttf")
                            .as_slice(),
                    ),
                    std::borrow::Cow::Borrowed(
                        include_bytes!("../../assets/fonts/inter/inter-latin-ext-opsz-normal.ttf")
                            .as_slice(),
                    ),
                ])
                .expect("the bundled fonts");
            cx.set_global(minicode_theme::minibot_tokens(mode));
        });
        capture.open(appearance, |_, _| CapturedCard);
        capture.settle("blocked-login");
        capture.save_png(&out.join(format!("account-blocked-{name}.png")));
    }
}
