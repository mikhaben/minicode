use minicode_protocol::sessions::{AgentRun, Block};

use super::tools::cap_tool_detail;
use super::{Edit, tool_call_id};

impl Edit<'_> {
    pub(super) fn record_agent_prompt(&mut self, call_id: &str, prompt: &str) {
        let Some(index) = self
            .blocks()
            .iter()
            .position(|block| tool_call_id(block) == Some(call_id))
        else {
            return;
        };
        let Block::Tool(prev) = &*self.blocks()[index] else {
            return;
        };
        let prompt = cap_tool_detail(Some(prompt));
        if prev.agent_run.as_ref().and_then(|run| run.prompt.as_ref()) == prompt.as_ref() {
            return;
        }
        let name = prev.title.clone();
        let Block::Tool(tool) = self.edit(index) else {
            return;
        };
        let run = tool.agent_run.get_or_insert_with(|| AgentRun {
            name,
            ..AgentRun::default()
        });
        run.prompt = prompt;
    }
}
