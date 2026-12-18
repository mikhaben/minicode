use super::*;
use minicode_app_client::rules::session_turns::TurnChanges;
use minicode_connection::minicode_protocol::sessions::Session;
use minicode_minibot_logic::rules::activity::turn_activity;
use std::collections::HashSet;

struct SourceActivity {
    source: Arc<AgentTurnView>,
    activity: TurnActivity,
    revision: u64,
}

#[derive(Default)]
pub(super) struct SourceTurns {
    grouped: Turns,
    activities: HashMap<String, SourceActivity>,
    native_agents: Vec<NativeAgent>,
    next_revision: u64,
}

impl SourceTurns {
    pub(super) fn group(&mut self, session: &Session) -> (Arc<Vec<Turn>>, TurnChanges) {
        let grouped = group_turns(&session.blocks, session, Some(&self.grouped));
        let changes = grouped.changes_since(Some(&self.grouped));
        self.grouped = grouped;
        (self.grouped.list().clone(), changes)
    }

    pub(super) fn prepare(&mut self, native_agents: &[NativeAgent]) -> HashSet<String> {
        let mut revised = HashSet::new();
        let native_changed = self.native_agents != native_agents;
        if native_changed {
            self.native_agents = native_agents.to_vec();
        }
        let mut retained = HashSet::new();
        for turn in self.grouped.list().iter() {
            let Turn::Agent(agent) = turn else {
                continue;
            };
            retained.insert(agent.id.as_str());
            if !native_changed
                && self
                    .activities
                    .get(&agent.id)
                    .is_some_and(|prepared| Arc::ptr_eq(&prepared.source, agent))
            {
                continue;
            }
            #[cfg(test)]
            gpui::frame_stats::count("activity preparations");
            let activity = turn_activity(agent, Some(&self.native_agents));
            let revision = self
                .activities
                .get(&agent.id)
                .filter(|prepared| prepared.activity == activity)
                .map(|prepared| prepared.revision)
                .unwrap_or_else(|| {
                    self.next_revision += 1;
                    revised.insert(agent.id.clone());
                    self.next_revision
                });
            self.activities.insert(
                agent.id.clone(),
                SourceActivity {
                    source: agent.clone(),
                    activity,
                    revision,
                },
            );
        }
        self.activities
            .retain(|id, _| retained.contains(id.as_str()));
        revised
    }

    pub(super) fn activity(&self, id: &str) -> &TurnActivity {
        &self.activities[id].activity
    }

    pub(super) fn revision(&self, id: &str) -> u64 {
        self.activities[id].revision
    }

    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_ownership_changes_activity_without_replacing_its_turn_and_removed_sources_are_forgotten()
     {
        let mut session: Session = serde_json::from_value(serde_json::json!({
            "id":"s", "cwd":"/w", "harness":"claude", "model":"m",
            "modelSettings":{}, "runtimeMode":"supervised", "title":"T", "blocks":[
                {"id":"u", "role":"user", "text":"Go", "turn":{"runId":"r", "state":"settled"}},
                {"id":"tool", "role":"tool", "callId":"native-call", "title":"Run build", "kind":"execute", "status":"completed", "background":true},
                {"id":"reply", "role":"assistant", "text":"Complete."}
            ]
        })).expect("synthetic session with a background tool");
        let mut sources = SourceTurns::default();
        let (before, _) = sources.group(&session);
        sources.prepare(&session.native_agents);
        let before_revision = sources.revision("agent:u");
        assert!(
            sources
                .activity("agent:u")
                .entries
                .iter()
                .any(|entry| matches!(entry, TurnEntry::Background(_)))
        );
        session.native_agents = serde_json::from_value(serde_json::json!([
            {"id":"native", "name":"Native", "sourceCallIds":["native-call"],
                "availability":"addressable", "profile":"stop_only"}
        ]))
        .expect("synthetic native agent ownership");
        let (after, _) = sources.group(&session);
        let (Turn::Agent(before), Turn::Agent(after)) = (&before[1], &after[1]) else {
            panic!("one reply")
        };
        assert!(Arc::ptr_eq(before, after));
        sources.prepare(&session.native_agents);
        assert!(
            !sources
                .activity("agent:u")
                .entries
                .iter()
                .any(|entry| matches!(entry, TurnEntry::Background(_)))
        );
        assert_eq!(
            sources.activity("agent:u"),
            &turn_activity(after, Some(&session.native_agents))
        );
        assert_ne!(sources.revision("agent:u"), before_revision);
        let owned_revision = sources.revision("agent:u");
        session.native_agents[0].name.push_str(" renamed");
        sources.group(&session);
        sources.prepare(&session.native_agents);
        assert_eq!(sources.revision("agent:u"), owned_revision);
        session.blocks.clear();
        assert!(sources.group(&session).0.is_empty());
        sources.prepare(&session.native_agents);
        assert!(sources.activities.is_empty());
        sources.clear();
        assert!(sources.native_agents.is_empty());
    }
}
