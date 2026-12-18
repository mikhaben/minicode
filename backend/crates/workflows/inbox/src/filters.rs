use std::collections::HashSet;

use jiff::Timestamp;
use jiff::civil::{DateTime, Time};
use jiff::tz::TimeZone;

use super::helpers::inbox_item_key;
use minicode_forges::helpers::{normalize_project_path, parse_timestamp_ms};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::inbox::{InboxItem, InboxKind, StateFilter};
use minicode_protocol::sessions::WorkItemKind;
use minicode_protocol::settings::{InboxFilters, InboxTime};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

pub(crate) fn fetch_state(filters: &InboxFilters) -> StateFilter {
    let status = filters.status;
    if status.closed || status.merged {
        return StateFilter::All;
    }
    if status.open || status.draft {
        StateFilter::Open
    } else {
        StateFilter::All
    }
}

pub(crate) fn time_floor(
    time: InboxTime,
    now: i64,
    zone: impl FnOnce() -> Result<TimeZone, BackendError>,
) -> Result<i64, BackendError> {
    match time {
        InboxTime::Today => {
            let zone = zone()?;
            let failed = |error: jiff::Error| {
                BackendError::new(
                    ErrorCode::Internal,
                    format!("cannot find today's local midnight: {error}"),
                )
            };
            let today = zone
                .to_datetime(Timestamp::from_millisecond(now).map_err(failed)?)
                .date();
            let midnight = zone
                .to_ambiguous_zoned(DateTime::from_parts(today, Time::midnight()))
                .compatible()
                .map_err(failed)?;
            Ok(midnight.timestamp().as_millisecond())
        }
        InboxTime::Week => Ok(now - 7 * DAY_MS),
        InboxTime::Month => Ok(now - 30 * DAY_MS),
        InboxTime::All | InboxTime::Unknown => Ok(0),
    }
}

pub(crate) fn visible_keys(
    items: &[InboxItem],
    filters: &InboxFilters,
    floor: i64,
) -> HashSet<String> {
    let hidden_projects: HashSet<String> = filters
        .hidden_projects
        .iter()
        .map(|path| normalize_project_path(path))
        .collect();
    let hidden_kinds: Vec<InboxKind> = filters
        .hidden_kinds
        .iter()
        .filter_map(|kind| match kind {
            WorkItemKind::Issue => Some(InboxKind::Issue),
            WorkItemKind::Pr => Some(InboxKind::Pr),
            WorkItemKind::Unknown => None,
        })
        .collect();
    let status = filters.status;
    let any_status = status.open || status.draft || status.closed || status.merged;
    items
        .iter()
        .filter(|item| {
            if !item.project_path.is_empty()
                && hidden_projects.contains(&normalize_project_path(&item.project_path))
            {
                return false;
            }
            if hidden_kinds.contains(&item.kind) {
                return false;
            }
            if floor != 0 && parse_timestamp_ms(&item.updated_at).is_none_or(|at| at < floor) {
                return false;
            }
            if !any_status {
                return true;
            }
            match status_label(item) {
                Status::Open => status.open,
                Status::Draft => status.draft,
                Status::Closed => status.closed,
                Status::Merged => status.merged,
            }
        })
        .map(inbox_item_key)
        .collect()
}

enum Status {
    Open,
    Draft,
    Closed,
    Merged,
}

fn status_label(item: &InboxItem) -> Status {
    if item.draft {
        Status::Draft
    } else if item.state == "merged" {
        Status::Merged
    } else if item.state == "closed" {
        Status::Closed
    } else {
        Status::Open
    }
}

#[cfg(test)]
mod floor_tests {
    use super::*;

    fn ms(text: &str) -> i64 {
        text.parse::<Timestamp>().unwrap().as_millisecond()
    }

    #[test]
    fn today_floors_at_local_midnight_even_when_dst_skips_it() {
        let now = ms("2026-03-08T15:00:00Z");
        let zone = |name: &str| {
            let zone = TimeZone::get(name).unwrap();
            move || Ok(zone)
        };
        assert_eq!(
            time_floor(InboxTime::Today, now, zone("America/New_York")).unwrap(),
            ms("2026-03-08T05:00:00Z")
        );
        assert_eq!(
            time_floor(InboxTime::Today, now, zone("America/Havana")).unwrap(),
            ms("2026-03-08T05:00:00Z")
        );
        assert_eq!(
            time_floor(InboxTime::Today, now, zone("Asia/Tokyo")).unwrap(),
            ms("2026-03-08T15:00:00Z")
        );
        assert_eq!(
            time_floor(InboxTime::Week, now, || panic!("week read the zone")).unwrap(),
            ms("2026-03-01T15:00:00Z")
        );
    }
}
