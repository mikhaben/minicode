use super::*;
use crate::readings::{ReadState, RingKey};
use minicode_app_client::rules::accounts::LoginProvider;

fn meter(id: &str, used: f64, minutes: u64, model_cap: bool) -> Meter {
    Meter {
        id: id.into(),
        label: id.into(),
        used,
        window_minutes: minutes,
        resets_at: Some(1_000),
        model_cap,
    }
}

fn reading(meters: Vec<Meter>) -> Reading {
    Reading {
        key: RingKey {
            provider: LoginProvider::Claude,
            account_id: "a".into(),
        },
        name: "Work".into(),
        email: Some("me@example.com".into()),
        plan: None,
        places: Vec::new(),
        active: true,
        meters,
        state: ReadState::Live,
        resets: Vec::new(),
        held_reset: None,
        needs_sign_in: false,
        connected: true,
    }
}

fn sample() -> Reading {
    reading(vec![
        meter("weekly:", 70., 10_080, false),
        meter("modelWeekly:Fable", 90., 10_080, true),
        meter("session:", 40., 300, false),
    ])
}

#[test]
fn selection_defaults_to_the_shortest_account_limit_never_a_model_cap() {
    let read = sample();
    assert_eq!(
        resolved(&read, &Scope::Primary).map(|m| m.id.as_str()),
        Some("session:")
    );
    let caps_only = reading(vec![meter("modelWeekly:Fable", 90., 10_080, true)]);
    assert_eq!(
        resolved(&caps_only, &Scope::Primary).map(|m| m.id.as_str()),
        Some("modelWeekly:Fable")
    );
}

#[test]
fn selection_falls_back_to_the_shortest_limit_when_a_picked_one_is_gone() {
    let read = sample();
    let gone = Scope::Window("monthly:".into());
    assert_eq!(
        resolved(&read, &gone).map(|m| m.id.as_str()),
        Some("session:")
    );
    assert_eq!(shown(&read, &gone), Scope::Window("session:".into()));
}

#[test]
fn selection_most_used_compares_every_limit() {
    let read = sample();
    assert_eq!(
        resolved(&read, &Scope::MostUsed).map(|m| m.id.as_str()),
        Some("modelWeekly:Fable")
    );
}

#[test]
fn selection_menu_offers_each_limit_then_most_used_and_shows_the_default_as_its_limit() {
    let read = sample();
    let labels: Vec<String> = options(&read).into_iter().map(|(_, label)| label).collect();
    assert_eq!(
        labels,
        ["weekly:", "modelWeekly:Fable", "session:", MOST_USED]
    );
    assert_eq!(
        shown(&read, &Scope::Primary),
        Scope::Window("session:".into())
    );
}

#[test]
fn selection_levels_follow_the_thresholds_in_either_order() {
    assert_eq!(level(49.9, 50., 80.), Level::Safe);
    assert_eq!(level(50., 50., 80.), Level::Warn);
    assert_eq!(level(80., 50., 80.), Level::Critical);
    assert_eq!(level(60., 80., 50.), Level::Warn);
}

#[test]
fn selection_a_stale_window_past_its_reset_reads_as_reset() {
    let window = meter("session:", 40., 300, false);
    assert!(reset_passed(&window, true, 2_000));
    assert!(!reset_passed(&window, false, 2_000));
    assert!(!reset_passed(&window, true, 500));
}
