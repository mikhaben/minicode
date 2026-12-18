use std::collections::HashMap;

use minicode_protocol::sessions::{HostSessionSummary, TurnState};

use crate::rules::agent_tree::RowAgentStatus;
use crate::rules::session_list::SessionRowStatus;

pub const WORK_SETTLE_MS: i64 = 3_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkEntry<'a> {
    pub key: &'a str,
    pub work: RowAgentStatus,
    pub over: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeldWork {
    pub shown: RowAgentStatus,
    pub until: Option<i64>,
}

pub type WorkHolds = HashMap<String, HeldWork>;

pub fn is_work_over(session: &HostSessionSummary) -> bool {
    session.archived
        || session.scheduled_resume_at.is_some()
        || session
            .latest_turn
            .as_ref()
            .is_some_and(|turn| turn.state == TurnState::Stopped || turn.quota.is_some())
}

pub fn hold_work(entries: &mut [WorkEntry], previous: &WorkHolds, now: i64) -> WorkHolds {
    let mut holds = WorkHolds::new();
    for entry in entries {
        let hold = match entry.work.status {
            SessionRowStatus::Working | SessionRowStatus::Background => Some(HeldWork {
                shown: entry.work,
                until: None,
            }),
            SessionRowStatus::Needs | SessionRowStatus::Sending => None,
            SessionRowStatus::Idle | SessionRowStatus::Unseen | SessionRowStatus::Failed => {
                previous
                    .get(entry.key)
                    .filter(|_| !entry.over)
                    .map(|held| (held.shown, held.until.unwrap_or(now + WORK_SETTLE_MS)))
                    .filter(|&(_, until)| now < until)
                    .map(|(shown, until)| HeldWork {
                        shown,
                        until: Some(until),
                    })
            }
        };
        if let Some(hold) = hold {
            entry.work = hold.shown;
            holds.insert(entry.key.to_owned(), hold);
        }
    }
    holds
}

pub fn work_hold_deadline(holds: &WorkHolds) -> Option<i64> {
    holds.values().filter_map(|held| held.until).min()
}

pub fn settling_work(holds: &WorkHolds, key: &str) -> Option<RowAgentStatus> {
    holds
        .get(key)
        .filter(|held| held.until.is_some())
        .map(|held| held.shown)
}
