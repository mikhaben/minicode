use serde_json::Value;

use super::SearchResult;
use minicode_protocol::search::{SearchState, SearchStatus};
use minicode_runtime::TopicItem;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct JobState {
    running: Option<u64>,
    state: SearchState,
    revision: u64,
}

impl JobState {
    pub(crate) fn pending() -> JobState {
        JobState {
            running: None,
            state: state(SearchStatus::Pending, SearchResult::default()),
            revision: 0,
        }
    }

    pub(crate) fn start(&mut self, generation: u64) -> Option<u64> {
        let replaced = self.running.replace(generation);
        self.set(state(SearchStatus::Running, SearchResult::default()));
        replaced
    }

    pub(crate) fn progress(&mut self, generation: u64, result: SearchResult) -> bool {
        if self.running != Some(generation) {
            return false;
        }
        self.set(state(SearchStatus::Running, result));
        true
    }

    pub(crate) fn finish(&mut self, generation: u64, last: SearchState) -> bool {
        if self.running != Some(generation) {
            return false;
        }
        self.running = None;
        self.set(last);
        true
    }

    pub(crate) fn retained(&self, subscribers: usize) -> bool {
        self.running.is_some() || subscribers > 0
    }

    #[cfg(test)]
    fn state(&self) -> &SearchState {
        &self.state
    }

    pub(crate) fn item(&self) -> TopicItem {
        TopicItem {
            data: serde_json::to_value(&self.state)
                .unwrap_or(Value::Null)
                .into(),
            cursor: self.revision.to_string(),
        }
    }

    fn set(&mut self, state: SearchState) {
        self.state = state;
        self.revision += 1;
    }
}

pub(crate) fn state(status: SearchStatus, result: SearchResult) -> SearchState {
    SearchState {
        status,
        matches: result.matches,
        truncated: result.truncated,
        error: None,
    }
}

pub(crate) fn cancelled() -> SearchState {
    state(SearchStatus::Cancelled, SearchResult::default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use minicode_protocol::search::SearchMatch;

    fn found(n: u64) -> SearchResult {
        SearchResult {
            matches: (1..=n)
                .map(|line| SearchMatch {
                    path: "/p/a.txt".to_owned(),
                    relative: "a.txt".to_owned(),
                    line,
                    column: 1,
                    preview: "needle".to_owned(),
                })
                .collect(),
            truncated: false,
        }
    }

    #[test]
    fn a_replaced_generation_can_neither_publish_nor_end_the_id() {
        let mut job = JobState::pending();
        assert_eq!(job.start(1), None);
        assert!(job.progress(1, found(1)));
        assert_eq!(job.start(2), Some(1));
        assert_eq!(job.state().status, SearchStatus::Running);
        assert!(
            job.state().matches.is_empty(),
            "the replacement starts empty"
        );
        let revision = job.item().cursor;

        assert!(!job.progress(1, found(3)));
        assert!(!job.finish(1, cancelled()));
        assert_eq!(job.item().cursor, revision, "nothing published");
        assert_eq!(job.state().status, SearchStatus::Running);
        assert!(job.retained(0), "the replacement still runs");

        assert!(job.progress(2, found(2)));
        assert!(job.finish(2, state(SearchStatus::Done, found(2))));
        assert_eq!(job.state().matches.len(), 2);
        assert!(
            !job.progress(2, found(5)),
            "a finished search publishes nothing more"
        );
        assert!(!job.finish(2, cancelled()));
        assert_eq!(job.state().status, SearchStatus::Done);
    }

    #[test]
    fn a_pending_id_turns_running_when_its_search_starts() {
        let mut job = JobState::pending();
        let pending = job.item();
        assert_eq!(pending.data.to_value()["status"], "pending");
        assert_eq!(pending.cursor, "0");
        assert!(!job.retained(0), "nobody holds a pending id");
        job.start(7);
        let running = job.item();
        assert_eq!(running.data.to_value()["status"], "running");
        assert_ne!(running.cursor, pending.cursor);
    }
}
