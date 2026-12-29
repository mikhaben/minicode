use minicode_app_client::rules::requests::{TurnRequest, waiting_requests};
pub use minicode_app_client::rules::session_sync::Synced;
use minicode_app_client::rules::session_sync::apply_session_sync_to;
use minicode_connection::minicode_protocol::sessions::{Block, HostSession, SessionSync};
use std::sync::Arc;

pub(crate) fn follow_grown_text(
    known: &mut HostSession,
    next: &HostSession,
    grown: &[Arc<Block>],
) -> bool {
    for text in grown {
        let blocks = &mut known.session.blocks;
        let Some(place) = blocks.iter().rposition(|block| block.id() == text.id()) else {
            return false;
        };
        blocks[place] = text.clone();
    }
    known.revision = next.revision;
    known.updated_at = next.updated_at;
    known.session.context = next.session.context.clone();
    known.session.blocks.len() == next.session.blocks.len()
}

#[derive(Debug, Default)]
pub struct LiveSession {
    value: Option<HostSession>,
}

impl LiveSession {
    pub fn seeded(value: HostSession) -> LiveSession {
        LiveSession { value: Some(value) }
    }

    pub fn value(&self) -> Option<&HostSession> {
        self.value.as_ref()
    }

    pub fn value_mut(&mut self) -> Option<&mut HostSession> {
        self.value.as_mut()
    }

    pub fn only_text_follows(&mut self, next: &HostSession) -> bool {
        let Some(known) = &mut self.value else {
            return false;
        };
        let blocks = std::mem::take(&mut known.session.blocks);
        let mut next = next.clone();
        next.revision = known.revision;
        next.updated_at = known.updated_at;
        next.session.context = known.session.context.clone();
        let same = *known == next;
        known.session.blocks = blocks;
        same
    }

    pub fn apply(&mut self, sync: SessionSync) -> Synced {
        apply_session_sync_to(&mut self.value, sync)
    }

    pub fn requests(&self) -> Vec<TurnRequest> {
        let Some(value) = self.value.as_ref() else {
            return Vec::new();
        };
        let mut requests: Vec<TurnRequest> = waiting_requests(value)
            .into_iter()
            .filter(|request| matches!(request, TurnRequest::Approval(_)))
            .collect();
        requests.extend(value.session.pending_question.clone().map(|question| {
            TurnRequest::Question {
                run_id: value.run_id.clone().filter(|run| !run.is_empty()),
                question,
            }
        }));
        requests
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn session(revision: u64, blocks: Value) -> Value {
        json!({
            "projectId": "p", "app": "minicode", "revision": revision, "runId": "run-1",
            "status": "running", "createdAt": 0, "updatedAt": 0,
            "session": {
                "id": "s", "harness": "claude", "model": "", "modelSettings": {},
                "runtimeMode": "supervised", "title": "S", "cwd": "/work/p", "blocks": blocks
            }
        })
    }

    fn sync(value: Value) -> SessionSync {
        serde_json::from_value(value).expect("session sync")
    }

    fn snapshot(blocks: Value) -> SessionSync {
        sync(json!({ "kind": "snapshot", "value": session(1, blocks) }))
    }

    #[test]
    fn the_running_turns_undecided_approvals_are_its_requests() {
        let mut live = LiveSession::default();
        live.apply(snapshot(json!([
            { "id": "u", "role": "user", "text": "Go", "turn": { "runId": "run-1", "state": "running" } },
            { "id": "p", "role": "approval", "text": "Run pnpm check", "requestId": "r2" },
            { "id": "d", "role": "approval", "text": "Edit", "requestId": "r3", "decided": "deny" }
        ])));
        let ids = live
            .requests()
            .iter()
            .map(|request| match request {
                TurnRequest::Approval(approval) => {
                    (approval.request_id.0.clone(), approval.run_id.clone())
                }
                TurnRequest::Question { .. } => panic!("no question was asked"),
            })
            .collect::<Vec<_>>();
        assert_eq!(ids, [("r2".to_owned(), Some("run-1".to_owned()))]);
    }

    #[test]
    fn a_pending_question_is_asked_even_after_its_run_settled() {
        let mut idle = session(1, json!([]));
        idle["status"] = json!("idle");
        idle["session"]["pendingQuestion"] = json!({
            "requestId": "q1",
            "questions": [{ "id": "a", "prompt": "Which?", "multiSelect": false, "allowCustom": false, "options": [] }]
        });
        let mut live = LiveSession::default();
        live.apply(sync(json!({ "kind": "snapshot", "value": idle })));
        match live.requests().as_slice() {
            [TurnRequest::Question { run_id, question }] => {
                assert_eq!(run_id.as_deref(), Some("run-1"));
                assert_eq!(question.request_id.0, "q1");
            }
            other => panic!("the idle session's question is not asked: {other:?}"),
        }
    }
}
