use crate::readings::{Meter, Reading};
use crate::settings::Scope;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Safe,
    Warn,
    Critical,
}

pub fn level(used: f64, warning_at: f64, critical_at: f64) -> Level {
    let warn = warning_at.min(critical_at);
    let critical = warning_at.max(critical_at);
    if used < warn {
        Level::Safe
    } else if used < critical {
        Level::Warn
    } else {
        Level::Critical
    }
}

pub fn resolved<'a>(reading: &'a Reading, scope: &Scope) -> Option<&'a Meter> {
    match scope {
        Scope::Primary => reading.primary(),
        Scope::MostUsed => reading.most_used(),
        Scope::Window(id) => reading.meter(id).or_else(|| reading.primary()),
    }
}

pub const MOST_USED: &str = "Most used";

pub fn options(reading: &Reading) -> Vec<(Scope, String)> {
    reading
        .meters
        .iter()
        .map(|meter| (Scope::Window(meter.id.clone()), meter.label.clone()))
        .chain([(Scope::MostUsed, MOST_USED.to_owned())])
        .collect()
}

pub fn shown(reading: &Reading, scope: &Scope) -> Scope {
    match scope {
        Scope::MostUsed => Scope::MostUsed,
        Scope::Primary | Scope::Window(_) => {
            resolved(reading, scope).map_or(Scope::Primary, |meter| Scope::Window(meter.id.clone()))
        }
    }
}

pub fn reset_passed(meter: &Meter, stale: bool, now: i64) -> bool {
    stale && meter.resets_at.is_some_and(|at| at <= now)
}

#[cfg(test)]
#[path = "selection_tests.rs"]
mod tests;
