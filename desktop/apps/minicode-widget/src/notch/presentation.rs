use minicode_app_client::rules::time::ClockFormat;
use minicode_ui::dates::system_dates;
use serde_json::json;

use super::faces::{RESET, face, initial, shown};
use super::selection::{level, reset_passed};
use crate::connect::Connection;
use crate::format::{Clock, caption, percent};
use crate::readings::{ReadState, Reading};
use crate::settings::{CardLayout, Settings};

pub fn snapshot(
    readings: &[Reading],
    connection: &Connection,
    settings: &Settings,
    now: i64,
) -> String {
    let zone = jiff::tz::TimeZone::system();
    let dates = system_dates();
    let clock = Clock {
        format: ClockFormat::TwentyFourHour,
        zone: &zone,
        text: &*dates,
    };
    let rings: Vec<_> = shown(readings, settings)
        .into_iter()
        .map(|reading| {
            let ring = face(reading, readings, settings, now);
            let mut meters: Vec<_> = reading.meters.iter().collect();
            if settings.layout == CardLayout::Spotlight
                && let Some(primary) = reading.primary()
            {
                meters.sort_by_key(|meter| meter.id != primary.id);
            }
            let meters: Vec<_> = meters
                .into_iter()
                .map(|meter| {
                    let passed = reset_passed(meter, ring.stale, now);
                    let label = if passed {
                        RESET.to_owned()
                    } else {
                        format!("{}%", percent(meter.used))
                    };
                    json!({
                        "id": meter.id,
                        "label": meter.label,
                        "used": meter.used,
                        "percent": label,
                        "level": level(meter.used, settings.warning_at, settings.critical_at),
                        "caption": caption(meter),
                        "passed": passed,
                        "reset": if passed { None } else { clock.reset_line(meter.resets_at, now) },
                    })
                })
                .collect();
            let resets: Vec<_> = reading
                .resets
                .iter()
                .filter(|_| settings.show_limit_resets && !ring.stale && !meters.is_empty())
                .map(|reset| {
                    let (value, stamp) = match (reset.unavailable.is_some(), reset.expires_at) {
                        (true, _) => ("held back", None),
                        (false, Some(at)) => ("until ", Some(clock.stamp(at, now))),
                        (false, None) => ("available", None),
                    };
                    json!({"id": reset.id, "title": reset.title, "value": value, "stamp": stamp})
                })
                .collect();
            let empty = meters.is_empty().then_some(match &reading.state {
                ReadState::Unavailable(message) | ReadState::Blocked(message) => message.as_str(),
                _ => "No reading yet",
            });
            json!({
                "key": ring.key.to_string(),
                "provider": ring.provider.as_str(),
                "fraction": ring.fraction,
                "level": ring.level,
                "spent": ring.spent,
                "stale": ring.stale,
                "headline": ring.headline,
                "letter": ring.letter,
                "active": ring.active,
                "name": reading.name,
                "initial": initial(&reading.name),
                "email": reading.email,
                "plan": reading.plan,
                "state": state_line(reading, connection, &clock, now),
                "empty": empty,
                "meters": meters,
                "resets": resets,
            })
        })
        .collect();
    json!({
        "side": settings.side,
        "display": settings.display,
        "size": settings.size,
        "cardTrigger": settings.card_trigger,
        "layout": settings.layout,
        "showInFullScreen": settings.show_in_full_screen,
        "rings": rings,
    })
    .to_string()
}

fn state_line(
    reading: &Reading,
    connection: &Connection,
    clock: &Clock,
    now: i64,
) -> Option<String> {
    if !reading.stale() {
        return None;
    }
    let cause = match (connection, &reading.state) {
        (Connection::Offline(message), _) => message.as_str(),
        _ if !reading.connected => "Connecting to Minicode",
        (_, ReadState::Stale(read)) => &read.error,
        _ => "Sign in again in Minicode",
    };
    if let ReadState::Stale(read) = &reading.state
        && read.read_at.is_some()
    {
        return Some(format!(
            "{cause} · {}",
            clock.last_reading(read.read_at, now)
        ));
    }
    Some(cause.to_owned())
}
