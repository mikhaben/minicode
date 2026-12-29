use std::collections::{HashMap, HashSet};

use serde_json::Value;

use super::protocol::{self, str_field};
use minicode_harness::api::HarnessEvent;
use minicode_protocol::sessions::NativeExecutionState;

pub(crate) const MAX_PENDING_SUBAGENT: usize = 64;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Child {
    Owned(String),
    Banked,
    Dropped,
    BankFull,
}

#[derive(Default)]
pub(crate) struct Subagents {
    owners: HashMap<String, String>,
    open: Vec<(String, String)>,
    banked: HashMap<String, Vec<(String, Value)>>,
    descendants: HashSet<String>,
    running: HashMap<String, String>,
    ended: HashSet<(String, String)>,
    interrupted: HashMap<String, String>,
    allowed: HashSet<String>,
    titles: HashMap<String, String>,
    native: HashMap<String, NativeChild>,
    row_titles: HashMap<String, String>,
}

#[derive(Debug, Default, Clone)]
pub(crate) struct NativeChild {
    pub direct: bool,
    pub parent: Option<String>,
    pub call: Option<String>,
    pub turn: Option<(String, NativeExecutionState)>,
}

impl Subagents {
    pub(crate) fn running_ids(&self) -> Vec<String> {
        let mut ids: Vec<_> = self
            .running
            .keys()
            .filter(|thread| self.descendants.contains(*thread))
            .cloned()
            .collect();
        ids.sort();
        ids
    }

    pub(crate) fn running_titles(&self) -> Vec<String> {
        self.running_ids()
            .iter()
            .map(|thread| {
                self.titles
                    .get(thread)
                    .cloned()
                    .unwrap_or_else(|| "Subagent".to_owned())
            })
            .collect()
    }

    pub(crate) fn native(&self) -> Vec<(String, NativeChild)> {
        let mut children: Vec<_> = self
            .native
            .iter()
            .filter(|(thread, _)| self.descendants.contains(*thread))
            .map(|(thread, child)| (thread.clone(), child.clone()))
            .collect();
        children.sort_by(|a, b| a.0.cmp(&b.0));
        children
    }

    pub(super) fn addressed(&self, thread: &str) -> Option<&NativeChild> {
        self.native
            .get(thread)
            .filter(|_| self.descendants.contains(thread))
    }

    pub(super) fn permit_start(&mut self, thread: &str) {
        self.allowed.insert(thread.to_owned());
    }

    pub(super) fn revoke(&mut self, thread: &str) {
        self.allowed.remove(thread);
    }

    pub(super) fn suppress_all(&mut self) {
        self.allowed.clear();
    }

    pub(crate) fn row_title(&self, call: &str) -> Option<&str> {
        self.row_titles.get(call).map(String::as_str)
    }

    fn native_turn(&mut self, thread: &str, turn: &str, state: NativeExecutionState) {
        self.native.entry(thread.to_owned()).or_default().turn = Some((turn.to_owned(), state));
    }

    pub(crate) fn running_turn(&self, thread: &str) -> Option<&str> {
        self.running
            .get(thread)
            .filter(|_| self.descendants.contains(thread))
            .map(String::as_str)
    }

    pub(crate) fn track(&mut self, root: &str, method: &str, params: &Value) {
        let thread_rec = params.get("thread");
        let Some(thread) =
            str_field(params, "threadId").or_else(|| thread_rec.and_then(|t| str_field(t, "id")))
        else {
            return;
        };
        if let Some(parent) = thread_rec.and_then(|t| str_field(t, "parentThreadId"))
            && (parent == root || self.descendants.contains(parent))
        {
            self.descendants.insert(thread.to_owned());
            let child = self.native.entry(thread.to_owned()).or_default();
            child.parent = (parent != root).then(|| parent.to_owned());
        }
        if thread != root
            && method == "thread/started"
            && let Some(record) = thread_rec
        {
            self.native.entry(thread.to_owned()).or_default().direct =
                record["canAcceptDirectInput"] == true;
        }
        if (method == "item/started" || method == "item/completed")
            && (thread == root || self.descendants.contains(thread))
            && let Some(item) = params.get("item")
        {
            for child in protocol::subagent_thread_ids(item) {
                if child != root {
                    let known = self.native.entry(child.clone()).or_default();
                    if known.parent.is_none() && thread != root {
                        known.parent = Some(thread.to_owned());
                    }
                    self.descendants.insert(child);
                }
            }
            for state in protocol::subagent_states(item) {
                let ended = if state.failed {
                    NativeExecutionState::Failed
                } else {
                    NativeExecutionState::Settled
                };
                if let Some(turn) = self.running.get(&state.thread).cloned() {
                    self.native_turn(&state.thread, &turn, ended);
                }
                self.end_running(&state.thread);
            }
        }
        if thread != root {
            let turn = protocol::turn_id(params);
            match method {
                "turn/started" => {
                    if let Some(turn) = turn
                        && !self.ended.contains(&(thread.to_owned(), turn.to_owned()))
                    {
                        let previous = self.running.insert(thread.to_owned(), turn.to_owned());
                        self.native_turn(thread, turn, NativeExecutionState::Running);
                        if let Some(previous) = previous
                            && previous != turn
                            && self.descendants.contains(thread)
                        {
                            self.revoke(thread);
                            self.ended.insert((thread.to_owned(), previous));
                        }
                    }
                }
                "turn/completed" | "turn/aborted"
                    if turn
                        .is_none_or(|turn| self.running.get(thread).is_some_and(|t| t == turn)) =>
                {
                    if let Some(turn) = self.running.get(thread).cloned() {
                        let ended = ended_state(method, params);
                        self.native_turn(thread, &turn, ended);
                    }
                    self.end_running(thread);
                }
                _ => {}
            }
        }
    }

    fn end_running(&mut self, thread: &str) {
        self.revoke(thread);
        self.titles.remove(thread);
        if let Some(ended) = self.running.remove(thread)
            && self.descendants.contains(thread)
        {
            self.ended.insert((thread.to_owned(), ended));
        }
    }

    pub(crate) fn interrupts(&mut self) -> Vec<(String, String)> {
        let mut due: Vec<(String, String)> = self
            .running
            .iter()
            .filter(|(thread, turn)| {
                self.descendants.contains(*thread)
                    && !self.allowed.contains(*thread)
                    && self.interrupted.get(*thread) != Some(*turn)
            })
            .map(|(thread, turn)| (thread.clone(), turn.clone()))
            .collect();
        for (thread, turn) in &due {
            self.interrupted.insert(thread.clone(), turn.clone());
        }
        due.sort();
        due
    }

    pub(crate) fn mark_interrupted(&mut self, thread: &str, turn: &str) {
        self.interrupted.insert(thread.to_owned(), turn.to_owned());
    }

    pub(crate) fn bind(
        &mut self,
        root: &str,
        method: &str,
        item: &Value,
    ) -> (bool, Vec<HarnessEvent>) {
        let is_subagent = matches!(
            str_field(item, "type"),
            Some("subAgentActivity" | "collabAgentToolCall")
        );
        if (method != "item/started" && method != "item/completed") || !is_subagent {
            return (false, Vec::new());
        }
        let Some(row) = str_field(item, "id") else {
            return (false, Vec::new());
        };
        let children: Vec<String> = protocol::subagent_thread_ids(item)
            .into_iter()
            .filter(|child| child != root)
            .collect();
        let model =
            str_field(item, "model").filter(|_| str_field(item, "tool") == Some("spawnAgent"));
        let mut updates = Vec::new();
        let mut claimed = 0;
        for child in &children {
            match self.owners.get(child) {
                Some(owner) => {
                    if let Some(model) = model {
                        updates.push(HarnessEvent::ToolUpdated {
                            call_id: owner.clone(),
                            title: None,
                            kind: Some("agent".into()),
                            status: None,
                            detail: None,
                            preview: None,
                            paths: Vec::new(),
                            agent_model: Some(model.to_owned()),
                        });
                    }
                    if owner != row {
                        claimed += 1;
                    }
                }
                None => {
                    self.owners.insert(child.clone(), row.to_owned());
                    self.native.entry(child.clone()).or_default().call = Some(row.to_owned());
                }
            }
        }
        (!children.is_empty() && claimed == children.len(), updates)
    }

    pub(crate) fn note_row(&mut self, event: &HarnessEvent) {
        let (call_id, title, kind, status) = match event {
            HarnessEvent::ToolStarted {
                call_id,
                title,
                kind,
                status,
                ..
            } => (call_id, Some(title.as_str()), kind, status),
            HarnessEvent::ToolUpdated {
                call_id,
                title,
                kind,
                status,
                ..
            } => (call_id, title.as_deref(), kind, status),
            _ => return,
        };
        if kind.as_deref() != Some("agent") {
            return;
        }
        self.open.retain(|(open, _)| open != call_id);
        if let Some(title) = title {
            self.row_titles.insert(call_id.clone(), title.to_owned());
        }
        if matches!(status.as_deref(), Some("in_progress" | "pending")) {
            let title = title.unwrap_or("Subagent").to_owned();
            self.open.push((call_id.clone(), title));
        }
    }

    pub(crate) fn settle(&mut self, item: &Value) -> Vec<HarnessEvent> {
        let mut settled = Vec::new();
        for state in protocol::subagent_states(item) {
            let Some(owner) = self.owners.get(&state.thread) else {
                continue;
            };
            let Some(at) = self.open.iter().position(|(open, _)| open == owner) else {
                continue;
            };
            let (call_id, title) = self.open.remove(at);
            settled.push(HarnessEvent::ToolUpdated {
                call_id,
                title: Some(title),
                kind: Some("agent".into()),
                status: Some(if state.failed { "failed" } else { "completed" }.into()),
                detail: state.message,
                preview: None,
                paths: Vec::new(),
                agent_model: None,
            });
        }
        settled
    }

    pub(crate) fn child(
        &mut self,
        thread: &str,
        method: &str,
        params: &Value,
        turn_running: bool,
    ) -> Child {
        if let Some(owner) = self.owners.get(thread) {
            return Child::Owned(owner.clone());
        }
        if !turn_running || !matches!(method, "item/started" | "item/completed" | "thread/started")
        {
            return Child::Dropped;
        }
        let bank = self.banked.entry(thread.to_owned()).or_default();
        if bank.len() >= MAX_PENDING_SUBAGENT {
            return Child::BankFull;
        }
        bank.push((method.to_owned(), params.clone()));
        Child::Banked
    }

    pub(crate) fn replay(&mut self, item: &Value) -> Vec<(String, String, Value)> {
        let mut out = Vec::new();
        for child in protocol::subagent_thread_ids(item) {
            let Some(owner) = self.owners.get(&child).cloned() else {
                continue;
            };
            for (method, params) in self.banked.remove(&child).unwrap_or_default() {
                out.push((owner.clone(), method, params));
            }
        }
        out
    }

    pub(crate) fn end_turn(&mut self) -> Vec<HarnessEvent> {
        for (thread, owner) in &self.owners {
            if let Some((_, title)) = self.open.iter().find(|(open, _)| open == owner)
                && self.running.contains_key(thread)
            {
                self.titles.insert(thread.clone(), title.clone());
            }
        }
        self.owners.clear();
        self.banked.clear();
        std::mem::take(&mut self.open)
            .into_iter()
            .map(|(call_id, title)| HarnessEvent::ToolUpdated {
                call_id,
                title: Some(title),
                kind: Some("agent".into()),
                status: Some("completed".into()),
                detail: None,
                preview: None,
                paths: Vec::new(),
                agent_model: None,
            })
            .collect()
    }
}

fn ended_state(method: &str, params: &Value) -> NativeExecutionState {
    let status = params
        .get("turn")
        .and_then(|turn| str_field(turn, "status"))
        .unwrap_or(if method == "turn/aborted" {
            "interrupted"
        } else {
            "completed"
        });
    match status {
        "failed" => NativeExecutionState::Failed,
        "interrupted" | "cancelled" => NativeExecutionState::Stopped,
        _ => NativeExecutionState::Settled,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn spawn() -> Value {
        json!({"id": "collab_1", "type": "collabAgentToolCall", "tool": "spawnAgent",
            "agentsStates": {"thr_child": {"status": "running"}}})
    }

    fn started(item: &Value) -> HarnessEvent {
        protocol::map_notification("item/started", &json!({"item": item}))
            .events
            .remove(0)
    }

    #[test]
    fn the_first_row_owns_a_child_and_its_state_settles_it() {
        let mut subagents = Subagents::default();
        assert_eq!(
            subagents.bind("thr_1", "item/started", &spawn()),
            (false, Vec::new())
        );
        subagents.note_row(&started(&spawn()));
        let again = json!({"id": "sa_1", "type": "subAgentActivity", "kind": "started",
            "agentThreadId": "thr_child"});
        assert!(subagents.bind("thr_1", "item/completed", &again).0);
        let wait = json!({"id": "collab_2", "type": "collabAgentToolCall", "tool": "wait",
            "receiverThreadIds": ["thr_child"],
            "agentsStates": {"thr_child": {"status": "completed", "message": "ok"}}});
        subagents.bind("thr_1", "item/completed", &wait);
        assert_eq!(
            subagents.settle(&wait),
            [HarnessEvent::ToolUpdated {
                call_id: "collab_1".into(),
                title: Some("Spawn subagent".into()),
                kind: Some("agent".into()),
                status: Some("completed".into()),
                detail: Some("ok".into()),
                preview: None,
                paths: Vec::new(),
                agent_model: None,
            }]
        );
        assert!(subagents.end_turn().is_empty());
    }

    #[test]
    fn early_child_work_is_banked_then_replayed() {
        let mut subagents = Subagents::default();
        let command = json!({"threadId": "thr_child", "item": {"id": "child_cmd",
            "type": "commandExecution", "command": "git diff", "status": "inProgress"}});
        assert_eq!(
            subagents.child("thr_child", "item/started", &command, true),
            Child::Banked
        );
        for _ in 1..MAX_PENDING_SUBAGENT {
            subagents.child("thr_child", "item/started", &command, true);
        }
        assert_eq!(
            subagents.child("thr_child", "item/started", &command, true),
            Child::BankFull
        );
        assert_eq!(
            subagents.child("thr_other", "item/started", &command, false),
            Child::Dropped
        );
        let activity = json!({"id": "sa_1", "type": "subAgentActivity", "kind": "started",
            "agentThreadId": "thr_child"});
        subagents.bind("thr_1", "item/completed", &activity);
        let replayed = subagents.replay(&activity);
        assert_eq!(replayed.len(), MAX_PENDING_SUBAGENT);
        assert_eq!(replayed[0].0, "sa_1");
        assert_eq!(
            subagents.child("thr_child", "item/completed", &command, true),
            Child::Owned("sa_1".into())
        );
    }

    #[test]
    fn a_completed_descendant_start_cannot_resurrect_protection() {
        for reported_by_parent in [false, true] {
            let mut subagents = Subagents::default();
            subagents.track(
                "root",
                "thread/started",
                &json!({"thread":{"id":"child","parentThreadId":"root"}}),
            );
            let first = json!({"threadId":"child","turn":{"id":"first"}});
            subagents.track("root", "turn/started", &first);
            if reported_by_parent {
                subagents.track("root", "item/completed", &json!({"threadId":"root", "item":{
                    "id":"wait", "type":"collabAgentToolCall", "tool":"wait",
                    "receiverThreadIds":["child"], "agentsStates":{"child":{"status":"completed"}}
                }}));
            } else {
                subagents.track("root", "turn/completed", &first);
            }
            subagents.track("root", "turn/started", &first);
            assert!(
                subagents.running_ids().is_empty(),
                "reported_by_parent={reported_by_parent}"
            );
            subagents.track(
                "root",
                "turn/started",
                &json!({"threadId":"child","turn":{"id":"next"}}),
            );
            subagents.track("root", "turn/completed", &first);
            assert_eq!(subagents.running_turn("child"), Some("next"));
            let newer = json!({"threadId":"child","turn":{"id":"newer"}});
            subagents.track("root", "turn/started", &newer);
            subagents.track(
                "root",
                "turn/started",
                &json!({"threadId":"child","turn":{"id":"next"}}),
            );
            assert_eq!(subagents.running_turn("child"), Some("newer"));
        }
    }

    #[test]
    fn running_descendant_turns_are_interrupted_once() {
        let mut subagents = Subagents::default();
        subagents.track(
            "thr_1",
            "item/started",
            &json!({"threadId": "thr_1", "item": {"id": "spawn", "type": "collabAgentToolCall",
                "tool": "spawnAgent", "receiverThreadIds": ["child", "finished"]}}),
        );
        for (thread, turn) in [("child", "child-turn"), ("finished", "finished-turn")] {
            subagents.track(
                "thr_1",
                "turn/started",
                &json!({"threadId": thread, "turn": {"id": turn}}),
            );
        }
        subagents.track(
            "thr_1",
            "turn/completed",
            &json!({"threadId": "finished", "turn": {"id": "finished-turn"}}),
        );
        subagents.track(
            "thr_1",
            "thread/started",
            &json!({"thread": {"id": "grandchild", "parentThreadId": "child"}}),
        );
        subagents.track(
            "thr_1",
            "turn/started",
            &json!({"threadId": "grandchild", "turn": {"id": "grandchild-turn"}}),
        );
        subagents.track(
            "thr_1",
            "turn/started",
            &json!({"threadId": "stranger", "turn": {"id": "stranger-turn"}}),
        );
        assert_eq!(
            subagents.interrupts(),
            [
                ("child".to_owned(), "child-turn".to_owned()),
                ("grandchild".to_owned(), "grandchild-turn".to_owned())
            ]
        );
        assert!(subagents.interrupts().is_empty());
    }
}
