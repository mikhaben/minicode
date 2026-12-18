use std::collections::{HashMap, HashSet};

use rusqlite::Connection;

use crate::store::AgentStore;
use minicode_protocol::sessions::{HostSessionSummary, SessionStatus, TurnState};
use minicode_sessions::errors::SessionError;
use minicode_sessions::store::SessionStore;

pub(crate) fn has_failed(summary: &HostSessionSummary) -> bool {
    summary
        .latest_turn
        .as_ref()
        .is_some_and(|turn| turn.state == TurnState::Failed)
        && !(summary.status == SessionStatus::Running || summary.background_tasks.unwrap_or(0) > 0)
}

#[derive(Debug, Default)]
pub(crate) struct Failures {
    failed: HashMap<String, Vec<String>>,
    below: HashMap<String, usize>,
}

impl Failures {
    pub(crate) fn load(conn: &Connection) -> Result<Failures, SessionError> {
        let mut failures = Failures::default();
        for id in AgentStore::new(conn).failed_turns(None)? {
            if failed(conn, &id)? {
                let above = ancestors(conn, &id)?;
                failures.insert(id, above);
            }
        }
        Ok(failures)
    }

    pub(crate) fn apply(
        &mut self,
        conn: &Connection,
        ids: &[String],
    ) -> Result<HashSet<String>, SessionError> {
        let mut flipped = HashSet::new();
        for id in ids {
            let now = failed(conn, id)?;
            if now == self.failed.contains_key(id) {
                continue;
            }
            let above = if now {
                let above = ancestors(conn, id)?;
                self.insert(id.clone(), above.clone());
                above
            } else {
                self.remove(id)
            };
            flipped.extend(above);
        }
        Ok(flipped)
    }

    pub(crate) fn below(&self, id: &str) -> bool {
        self.below.get(id).is_some_and(|count| *count > 0)
    }

    fn insert(&mut self, id: String, above: Vec<String>) {
        for ancestor in &above {
            *self.below.entry(ancestor.clone()).or_default() += 1;
        }
        self.failed.insert(id, above);
    }

    fn remove(&mut self, id: &str) -> Vec<String> {
        let above = self.failed.remove(id).unwrap_or_default();
        for ancestor in &above {
            if let Some(count) = self.below.get_mut(ancestor) {
                *count -= 1;
                if *count == 0 {
                    self.below.remove(ancestor);
                }
            }
        }
        above
    }
}

fn failed(conn: &Connection, id: &str) -> Result<bool, SessionError> {
    if AgentStore::new(conn).failed_turns(Some(id))?.is_empty() {
        return Ok(false);
    }
    Ok(SessionStore::summary(conn, id)?.is_some_and(|summary| has_failed(&summary)))
}

fn ancestors(conn: &Connection, id: &str) -> Result<Vec<String>, SessionError> {
    let agents = AgentStore::new(conn);
    let mut above: Vec<String> = Vec::new();
    let mut next = agents.parent(id)?;
    while let Some(parent) = next {
        if parent == id || above.contains(&parent) {
            break;
        }
        next = agents.parent(&parent)?;
        above.push(parent);
    }
    Ok(above)
}
