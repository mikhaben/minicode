use super::*;
use minicode_app_client::rules::agent_tree::AgentTreeRow;
#[derive(Clone, Debug, PartialEq)]
pub struct ChildAgent {
    pub row: AgentTreeRow,
}

impl Transcript {
    pub fn set_child_agents(&mut self, agents: Vec<ChildAgent>) -> bool {
        let changed = self.child_agents != agents;
        if changed {
            self.child_agent_ids = agents.iter().map(|agent| agent.row.id.clone()).collect();
        }
        self.child_agents = agents;
        changed
    }

    pub fn has_child_row(&self, session_id: &str) -> bool {
        self.child_agent_ids.contains(session_id)
    }
}
