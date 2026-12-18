use std::collections::HashSet;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use minicode_protocol::HarnessId;
use minicode_protocol::agent::WatchedRow;
use minicode_protocol::sessions::HostSessionSummary;

use super::catalog::HARNESSES;
use super::session_list::{flat_list_roots, is_row_busy, is_session_busy};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SessionTimeFilter {
    #[default]
    All,
    Today,
    LastWeek,
    LastMonth,
}

impl SessionTimeFilter {
    pub const ALL: [SessionTimeFilter; 4] = [
        SessionTimeFilter::All,
        SessionTimeFilter::Today,
        SessionTimeFilter::LastWeek,
        SessionTimeFilter::LastMonth,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            SessionTimeFilter::All => "all",
            SessionTimeFilter::Today => "today",
            SessionTimeFilter::LastWeek => "7d",
            SessionTimeFilter::LastMonth => "30d",
        }
    }

    pub fn parse(text: &str) -> Option<SessionTimeFilter> {
        SessionTimeFilter::ALL
            .into_iter()
            .find(|filter| filter.as_str() == text)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SessionStatusFilter {
    pub working: bool,
    pub needs_approval: bool,
    pub done: bool,
}

impl SessionStatusFilter {
    pub fn any(self) -> bool {
        self.working || self.needs_approval || self.done
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionSidebarFilters {
    pub show_archived: bool,
    pub hidden_harnesses: Vec<HarnessId>,
    pub time: SessionTimeFilter,
    pub status: SessionStatusFilter,
}

pub struct StatusSets<'a> {
    pub busy: &'a HashSet<String>,
    pub approval: &'a HashSet<String>,
    pub done: &'a HashSet<String>,
}

impl SessionSidebarFilters {
    pub fn is_active(&self) -> bool {
        self.show_archived
            || !self.hidden_harnesses.is_empty()
            || self.time != SessionTimeFilter::All
            || self.status.any()
    }

    pub fn keeps(
        &self,
        summary: &HostSessionSummary,
        time_start_ms: i64,
        sets: &StatusSets,
    ) -> bool {
        keeps_archive(summary, self.show_archived)
            && keeps_harness(summary, &self.hidden_harnesses)
            && keeps_time(summary, self.time, time_start_ms)
            && keeps_status(summary, self.status, sets)
    }
}

pub fn harnesses_in_sessions<'a>(
    rows: impl IntoIterator<Item = &'a HostSessionSummary>,
) -> Vec<HarnessId> {
    let seen: HashSet<HarnessId> = rows.into_iter().map(|row| row.harness).collect();
    HARNESSES
        .into_iter()
        .filter(|harness| seen.contains(harness))
        .collect()
}

pub fn keeps_archive(summary: &HostSessionSummary, show_archived: bool) -> bool {
    summary.archived == show_archived
}

pub fn keeps_harness(summary: &HostSessionSummary, hidden: &[HarnessId]) -> bool {
    !hidden.contains(&summary.harness)
}

pub fn keeps_time(summary: &HostSessionSummary, time: SessionTimeFilter, start_ms: i64) -> bool {
    time == SessionTimeFilter::All || summary.updated_at >= start_ms
}

pub fn keeps_status(
    summary: &HostSessionSummary,
    status: SessionStatusFilter,
    sets: &StatusSets,
) -> bool {
    !status.any()
        || (status.working && sets.busy.contains(&summary.id))
        || (status.needs_approval && sets.approval.contains(&summary.id))
        || (status.done && sets.done.contains(&summary.id))
}

pub fn time_filter_start(time: SessionTimeFilter, now_ms: i64, tz: &TimeZone) -> i64 {
    match time {
        SessionTimeFilter::All => 0,
        SessionTimeFilter::Today => Timestamp::from_millisecond(now_ms)
            .ok()
            .and_then(|now| now.to_zoned(tz.clone()).start_of_day().ok())
            .map_or(now_ms, |midnight| midnight.timestamp().as_millisecond()),
        SessionTimeFilter::LastWeek => now_ms - 7 * DAY_MS,
        SessionTimeFilter::LastMonth => now_ms - 30 * DAY_MS,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivityRow {
    pub id: String,
    pub revision: u64,
    pub parent_session_id: Option<String>,
    pub at_work: bool,
}

impl ActivityRow {
    pub fn of_summary(row: &HostSessionSummary) -> Self {
        ActivityRow {
            id: row.id.clone(),
            revision: row.revision,
            parent_session_id: row.parent_session_id.clone(),
            at_work: !row.needs_input && is_session_busy(row, false),
        }
    }

    pub fn of_watched(
        id: String,
        parent_session_id: Option<String>,
        revision: u64,
        row: &WatchedRow,
    ) -> Self {
        ActivityRow {
            id,
            revision,
            parent_session_id,
            at_work: !row.needs_input
                && is_row_busy(
                    row.status,
                    row.background_agents,
                    row.sending,
                    row.background_tasks,
                ),
        }
    }
}

pub fn with_activity(rows: &[HostSessionSummary], active: &[ActivityRow]) -> Vec<ActivityRow> {
    let mut merged: Vec<ActivityRow> = rows.iter().map(ActivityRow::of_summary).collect();
    for row in active {
        match merged.iter_mut().find(|listed| listed.id == row.id) {
            Some(listed) if row.revision > listed.revision => *listed = row.clone(),
            Some(_) => {}
            None => merged.push(row.clone()),
        }
    }
    merged
}

pub fn project_working(
    rows: &[HostSessionSummary],
    active: &[ActivityRow],
    sessions: &[&HostSessionSummary],
) -> bool {
    let shown: HashSet<&str> = flat_list_roots(sessions, sessions, |row| *row)
        .into_iter()
        .map(|row| row.id.as_str())
        .collect();
    let tree = with_activity(rows, active);
    let below = |root: &str| {
        let mut parents = vec![root.to_owned()];
        let mut found: Vec<&ActivityRow> = Vec::new();
        while let Some(parent) = parents.pop() {
            for row in tree
                .iter()
                .filter(|row| row.parent_session_id.as_deref() == Some(parent.as_str()))
            {
                if !found.iter().any(|seen| seen.id == row.id) {
                    found.push(row);
                    parents.push(row.id.clone());
                }
            }
        }
        found
    };
    tree.iter().any(|row| {
        rows.iter().any(|own| own.id == row.id)
            && shown.contains(row.id.as_str())
            && (row.at_work || below(&row.id).into_iter().any(|row| row.at_work))
    })
}
