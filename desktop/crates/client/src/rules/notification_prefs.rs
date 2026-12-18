use std::collections::BTreeMap;

use jiff::tz::TimeZone;
use minicode_protocol::settings::{Mute, NotificationCategory, NotificationPreference};

use crate::rules::time::{ClockFormat, DateText, format_clock, format_day_time, local_day};

pub type Preferences = BTreeMap<String, NotificationPreference>;

pub const CATEGORIES: [(NotificationCategory, &str); 5] = [
    (
        NotificationCategory::PullRequests,
        "Pull requests / Merge requests",
    ),
    (NotificationCategory::Issues, "Issues"),
    (NotificationCategory::AgentFinished, "Agent finished"),
    (
        NotificationCategory::AgentInput,
        "Agent approvals and questions",
    ),
    (NotificationCategory::Reminders, "Reminders"),
];

pub const MUTE_HOURS: [u64; 3] = [1, 4, 8];
const HOUR_MS: u64 = 3_600_000;
pub const MUTED_FOREVER: &str = "Muted until resumed";
pub const UNTIL_RESUMED: &str = "Until resumed";
pub const CHOOSE_DATE: &str = "Choose date and time";
pub const MUTE_CUSTOM: &str = "mute:custom";
pub const MUTE_INDEFINITE: &str = "mute:indefinite";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Muted {
    Off,
    Forever,
    Until(u64),
}

pub fn muted(preference: &NotificationPreference) -> Muted {
    match preference.muted {
        None => Muted::Off,
        Some(Mute::Forever | Mute::Unknown) => Muted::Forever,
        Some(Mute::Until(until)) => Muted::Until(until),
    }
}

pub fn is_muted(preference: &NotificationPreference, now: u64) -> bool {
    match muted(preference) {
        Muted::Off => false,
        Muted::Forever => true,
        Muted::Until(until) => until > now,
    }
}

pub fn allows_indicator(
    preferences: &Preferences,
    project_id: &str,
    category: NotificationCategory,
    now: u64,
) -> bool {
    preferences.get(project_id).is_none_or(|preference| {
        !is_muted(preference, now) && !preference.disabled.contains(&category)
    })
}

pub fn next_deadline(preferences: &Preferences, now: u64) -> Option<u64> {
    preferences
        .values()
        .filter_map(|preference| match muted(preference) {
            Muted::Until(until) if until > now => Some(until),
            _ => None,
        })
        .min()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MuteChange {
    Forever,
    Until(u64),
    Resume,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Patch {
    pub disabled: Option<Vec<NotificationCategory>>,
    pub mute: Option<MuteChange>,
}

pub fn updated(
    preferences: &Preferences,
    project_ids: &[String],
    patch: &Patch,
    now: u64,
) -> Preferences {
    let mut next = preferences.clone();
    for id in project_ids {
        let previous = preferences.get(id);
        let mut preference = previous.cloned().unwrap_or(NotificationPreference {
            disabled: Vec::new(),
            muted: None,
            resumed_at: None,
            enabled_after: BTreeMap::new(),
        });
        if let Some(disabled) = &patch.disabled {
            for category in previous
                .map(|previous| previous.disabled.as_slice())
                .unwrap_or_default()
                .iter()
                .filter(|category| !disabled.contains(category))
            {
                preference.enabled_after.insert(*category, now);
            }
            preference.disabled = disabled.clone();
        }
        match patch.mute {
            None => {}
            Some(MuteChange::Forever) => preference.muted = Some(Mute::Forever),
            Some(MuteChange::Until(until)) => preference.muted = Some(Mute::Until(until)),
            Some(MuteChange::Resume) => {
                if previous.is_some_and(|previous| previous.muted.is_some()) {
                    preference.resumed_at = Some(now);
                }
                preference.muted = None;
            }
        }
        next.insert(id.clone(), preference);
    }
    next
}

pub fn toggled_category(
    preferences: &Preferences,
    project_id: &str,
    category: NotificationCategory,
    enabled: bool,
) -> Vec<NotificationCategory> {
    let disabled = preferences
        .get(project_id)
        .map(|preference| preference.disabled.clone())
        .unwrap_or_default();
    if enabled {
        disabled.into_iter().filter(|id| *id != category).collect()
    } else if disabled.contains(&category) {
        disabled
    } else {
        disabled.into_iter().chain([category]).collect()
    }
}

pub struct Clock<'a> {
    pub format: ClockFormat,
    pub tz: &'a TimeZone,
    pub text: &'a dyn DateText,
}

pub fn mute_status(
    preference: Option<&NotificationPreference>,
    now: u64,
    clock: &Clock,
) -> Option<String> {
    let preference = preference.filter(|preference| is_muted(preference, now))?;
    Some(match muted(preference) {
        Muted::Until(until) => format!(
            "Muted until {}",
            format_day_time(until as i64, now as i64, clock.format, clock.tz, clock.text)
        ),
        Muted::Off | Muted::Forever => MUTED_FOREVER.to_owned(),
    })
}

pub fn group_mute_status(
    preferences: &Preferences,
    project_ids: &[String],
    now: u64,
    clock: &Clock,
) -> Option<String> {
    let muted = project_ids
        .iter()
        .filter(|id| {
            preferences
                .get(*id)
                .is_some_and(|preference| is_muted(preference, now))
        })
        .count();
    match (muted, project_ids) {
        (0, _) => None,
        (_, [only]) => mute_status(preferences.get(only), now, clock),
        (muted, all) => Some(format!("{muted} of {} projects muted", all.len())),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MutePreset {
    pub id: String,
    pub label: String,
}

pub fn mute_presets(now: u64, clock: &Clock) -> Vec<MutePreset> {
    let today = local_day(now as i64, clock.tz);
    let mut presets: Vec<MutePreset> = MUTE_HOURS
        .iter()
        .map(|hours| {
            let until = now + hours * HOUR_MS;
            let unit = if *hours == 1 { "hour" } else { "hours" };
            let day = if local_day(until as i64, clock.tz) == today {
                ""
            } else {
                "Tomorrow, "
            };
            let time = format_clock(until as i64, clock.format, clock.tz, clock.text);
            MutePreset {
                id: format!("mute:{hours}"),
                label: format!("{hours} {unit} ({day}{time})"),
            }
        })
        .collect();
    presets.push(MutePreset {
        id: MUTE_INDEFINITE.to_owned(),
        label: UNTIL_RESUMED.to_owned(),
    });
    presets.push(MutePreset {
        id: MUTE_CUSTOM.to_owned(),
        label: CHOOSE_DATE.to_owned(),
    });
    presets
}

pub fn preset_mute(id: &str, now: u64) -> Option<MuteChange> {
    if id == MUTE_INDEFINITE {
        return Some(MuteChange::Forever);
    }
    let hours: u64 = id.strip_prefix("mute:")?.parse().ok()?;
    MUTE_HOURS
        .contains(&hours)
        .then(|| MuteChange::Until(now + hours * HOUR_MS))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_000_000;

    fn muted_until(until: Option<Mute>) -> Preferences {
        BTreeMap::from([(
            "p".to_owned(),
            NotificationPreference {
                disabled: vec![NotificationCategory::Issues],
                muted: until,
                resumed_at: None,
                enabled_after: BTreeMap::new(),
            },
        )])
    }

    #[test]
    fn a_timed_mute_ends_at_its_deadline_and_a_forever_mute_stays_until_resumed() {
        let timed = muted_until(Some(Mute::Until(NOW + 10)));
        assert!(is_muted(&timed["p"], NOW + 9));
        assert!(!is_muted(&timed["p"], NOW + 10));
        assert_eq!(next_deadline(&timed, NOW), Some(NOW + 10));
        assert_eq!(next_deadline(&timed, NOW + 10), None);
        let forever = muted_until(Some(Mute::Forever));
        assert!(is_muted(&forever["p"], u64::MAX));
        assert!(!allows_indicator(
            &timed,
            "p",
            NotificationCategory::AgentFinished,
            NOW
        ));
        assert!(!allows_indicator(
            &timed,
            "p",
            NotificationCategory::Issues,
            NOW + 20
        ));
        assert!(allows_indicator(
            &timed,
            "other",
            NotificationCategory::AgentFinished,
            NOW
        ));
    }

    #[test]
    fn resuming_and_reenabling_record_when_they_happened() {
        let forever = muted_until(Some(Mute::Forever));
        let ids = ["p".to_owned()];
        let resumed = updated(
            &forever,
            &ids,
            &Patch {
                mute: Some(MuteChange::Resume),
                ..Patch::default()
            },
            NOW,
        );
        assert_eq!(resumed["p"].resumed_at, Some(NOW));
        assert_eq!(resumed["p"].muted, None);
        let reenabled = updated(
            &resumed,
            &ids,
            &Patch {
                disabled: Some(Vec::new()),
                ..Patch::default()
            },
            NOW + 50,
        );
        assert_eq!(
            reenabled["p"].enabled_after[&NotificationCategory::Issues],
            NOW + 50
        );
        assert!(reenabled["p"].disabled.is_empty());
        let unmuted = updated(
            &BTreeMap::new(),
            &ids,
            &Patch {
                mute: Some(MuteChange::Resume),
                ..Patch::default()
            },
            NOW,
        );
        assert_eq!(
            unmuted["p"].resumed_at, None,
            "resuming what was never muted"
        );
    }

    #[test]
    fn a_preset_names_its_deadline_and_maps_to_a_mute() {
        assert_eq!(
            preset_mute("mute:4", NOW),
            Some(MuteChange::Until(NOW + 4 * HOUR_MS))
        );
        assert_eq!(preset_mute(MUTE_INDEFINITE, NOW), Some(MuteChange::Forever));
        assert_eq!(preset_mute("mute:3", NOW), None);
        assert_eq!(preset_mute(MUTE_CUSTOM, NOW), None);
    }
}
