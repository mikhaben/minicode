use std::collections::HashMap;

use minicode_protocol::sessions::{HostSessionSummary, TurnState};

use crate::rules::session_list::SessionRowStatus;

pub const WORK_SETTLE_MS: i64 = 3_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkEntry<'a> {
    pub key: &'a str,
    pub status: SessionRowStatus,
    pub over: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkHold {
    Working,
    Settling { until: i64 },
}

pub type WorkHolds = HashMap<String, WorkHold>;

pub fn is_work_over(session: &HostSessionSummary) -> bool {
    session.archived
        || session.scheduled_resume_at.is_some()
        || session
            .latest_turn
            .as_ref()
            .is_some_and(|turn| turn.state == TurnState::Stopped || turn.quota.is_some())
}

pub fn hold_work(entries: &[WorkEntry], previous: &WorkHolds, now: i64) -> WorkHolds {
    let mut holds = WorkHolds::new();
    for entry in entries {
        let hold = match entry.status {
            SessionRowStatus::Working | SessionRowStatus::Background => Some(WorkHold::Working),
            SessionRowStatus::Needs | SessionRowStatus::Sending => None,
            SessionRowStatus::Idle | SessionRowStatus::Unseen | SessionRowStatus::Failed => {
                previous
                    .get(entry.key)
                    .filter(|_| !entry.over)
                    .map(|held| match *held {
                        WorkHold::Working => now + WORK_SETTLE_MS,
                        WorkHold::Settling { until } => until,
                    })
                    .filter(|&until| now < until)
                    .map(|until| WorkHold::Settling { until })
            }
        };
        if let Some(hold) = hold {
            holds.insert(entry.key.to_owned(), hold);
        }
    }
    holds
}

pub fn work_hold_deadline(holds: &WorkHolds) -> Option<i64> {
    holds
        .values()
        .filter_map(|held| match *held {
            WorkHold::Working => None,
            WorkHold::Settling { until } => Some(until),
        })
        .min()
}

pub fn keeps_working_place(holds: &WorkHolds, key: &str) -> bool {
    matches!(holds.get(key), Some(WorkHold::Settling { .. }))
}
