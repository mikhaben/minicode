use super::*;
use crate::readings::{Meter, ReadState};
use crate::settings::{Ring, Scope};

fn reading(provider: LoginProvider, id: &str, name: &str, used: f64, state: ReadState) -> Reading {
    Reading {
        key: RingKey {
            provider,
            account_id: id.into(),
        },
        name: name.into(),
        email: None,
        plan: None,
        places: Vec::new(),
        active: true,
        meters: vec![Meter {
            id: "session:".into(),
            label: "5-hour".into(),
            used,
            window_minutes: 300,
            resets_at: Some(5_000),
            model_cap: false,
        }],
        state,
        resets: Vec::new(),
        held_reset: None,
        needs_sign_in: false,
        connected: true,
    }
}

fn sample() -> Vec<Reading> {
    vec![
        reading(LoginProvider::Claude, "a", "work", 62., ReadState::Live),
        reading(
            LoginProvider::Claude,
            "b",
            "side",
            85.,
            ReadState::Unavailable("Offline".into()),
        ),
        reading(LoginProvider::Codex, "c", "dev", 100., ReadState::Live),
    ]
}

#[test]
fn faces_follow_the_users_order_and_hide_switched_off_rings() {
    let readings = sample();
    let mut settings = Settings {
        order: vec![readings[2].key.clone()],
        ..Settings::default()
    };
    settings.set_ring(
        &readings[1].key,
        Ring {
            visible: false,
            scope: Scope::Primary,
        },
    );
    let ids: Vec<String> = faces(&readings, &settings, 0)
        .iter()
        .map(|f| f.key.account_id.clone())
        .collect();
    assert_eq!(ids, ["c", "a"]);
}

#[test]
fn faces_hide_inactive_accounts_only_when_asked() {
    let readings = sample();
    let mut settings = Settings::default();
    assert_eq!(faces(&readings, &settings, 0).len(), 3);
    settings.hide_inactive = true;
    let ids: Vec<String> = faces(&readings, &settings, 0)
        .iter()
        .map(|f| f.key.account_id.clone())
        .collect();
    assert_eq!(ids, ["a", "c"]);
}

#[test]
fn faces_quote_the_percent_and_tone_by_the_thresholds() {
    let readings = sample();
    let all = faces(&readings, &Settings::default(), 0);
    assert_eq!(all[0].headline, "62%");
    assert_eq!(all[0].level, Level::Warn);
    assert_eq!(all[2].level, Level::Critical);
    assert!(all[2].spent);
    assert_eq!(all[0].letter.as_deref(), Some("W"));
    assert_eq!(all[2].letter, None);
    assert!(all[0].active && !all[2].active);
}

#[test]
fn faces_read_reset_once_a_stale_window_has_reset() {
    let mut readings = sample();
    readings[0].connected = false;
    let face = &faces(&readings, &Settings::default(), 10_000)[0];
    assert_eq!(face.headline, RESET);
    assert_eq!(face.fraction, None);
    assert!(face.stale);
}
