use minicode_app_client::rules::accounts::LoginProvider;

use super::selection::{Level, level, reset_passed, resolved};
use crate::readings::{Reading, RingKey};
use crate::settings::Settings;

pub const NO_READING: &str = "—";
pub const RESET: &str = "Reset";

#[derive(Clone, Debug, PartialEq)]
pub struct Face {
    pub key: RingKey,
    pub provider: LoginProvider,
    pub fraction: Option<f32>,
    pub level: Level,
    pub spent: bool,
    pub stale: bool,
    pub headline: String,
    pub letter: Option<String>,
    pub active: bool,
}

pub fn shown<'a>(readings: &'a [Reading], settings: &Settings) -> Vec<&'a Reading> {
    let keys: Vec<RingKey> = readings
        .iter()
        .filter(|reading| settings.ring(&reading.key).visible)
        .filter(|reading| !settings.hide_inactive || !reading.inactive())
        .map(|reading| reading.key.clone())
        .collect();
    settings
        .in_order(&keys)
        .iter()
        .filter_map(|key| readings.iter().find(|reading| &reading.key == key))
        .collect()
}

#[cfg(test)]
pub fn faces(readings: &[Reading], settings: &Settings, now: i64) -> Vec<Face> {
    shown(readings, settings)
        .into_iter()
        .map(|reading| face(reading, readings, settings, now))
        .collect()
}

pub fn face(reading: &Reading, all: &[Reading], settings: &Settings, now: i64) -> Face {
    let stale = reading.stale();
    let meter = resolved(reading, &settings.ring(&reading.key).scope);
    let passed = meter.is_some_and(|meter| reset_passed(meter, stale, now));
    let shown = meter.filter(|_| !passed);
    let used = shown.map_or(0., |meter| meter.used);
    let several = all
        .iter()
        .filter(|other| other.key.provider == reading.key.provider)
        .count()
        > 1;
    Face {
        key: reading.key.clone(),
        provider: reading.key.provider,
        fraction: shown.map(|meter| (meter.used / 100.).clamp(0., 1.) as f32),
        level: level(used, settings.warning_at, settings.critical_at),
        spent: shown.is_some() && used >= 100.,
        stale,
        headline: if passed {
            RESET.to_owned()
        } else {
            shown.map_or_else(
                || NO_READING.to_owned(),
                |meter| format!("{}%", crate::format::percent(meter.used)),
            )
        },
        letter: several.then(|| initial(&reading.name)),
        active: several && !stale && reading.active,
    }
}

pub fn initial(name: &str) -> String {
    name.chars()
        .find(|char| char.is_alphanumeric())
        .map_or_else(|| "?".to_owned(), |char| char.to_uppercase().collect())
}

#[cfg(test)]
#[path = "faces_tests.rs"]
mod tests;
