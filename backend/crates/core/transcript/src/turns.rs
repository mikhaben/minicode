use std::collections::HashSet;
use std::sync::Arc;

use minicode_protocol::sessions::{
    Block, LatestTurn, NativeAgent, NativeAvailability, NativeExecutionState,
    NativeInteractionKind, NoticeKind, Session, SystemBlock, ToolBlock, TurnState, UserBlock,
};

pub fn last_turn_block(blocks: &[Arc<Block>]) -> Option<usize> {
    blocks
        .iter()
        .rposition(|block| matches!(&**block, Block::User(user) if starts_turn(user)))
}

pub fn reset_boundary(blocks: &[Arc<Block>]) -> Option<usize> {
    blocks.iter().rposition(|block| {
        matches!(
            &**block,
            Block::System(SystemBlock {
                notice: Some(NoticeKind::Reset),
                ..
            })
        )
    })
}

pub fn since_reset(blocks: &[Arc<Block>]) -> &[Arc<Block>] {
    match reset_boundary(blocks) {
        Some(at) => &blocks[at + 1..],
        None => blocks,
    }
}

pub fn recorded_turn_block(blocks: &[Arc<Block>], run_id: &str) -> Option<usize> {
    blocks.iter().rposition(|block| match &**block {
        Block::User(UserBlock {
            turn: Some(turn), ..
        }) => turn.run_id == run_id,
        _ => false,
    })
}

pub fn ended_turn(
    run_id: &str,
    interrupted: bool,
    cancelled: bool,
    error: Option<String>,
) -> LatestTurn {
    let (state, error) = if interrupted {
        (TurnState::Interrupted, None)
    } else if cancelled {
        (TurnState::Stopped, None)
    } else if let Some(error) = error {
        (TurnState::Failed, Some(error))
    } else {
        (TurnState::Settled, None)
    };
    LatestTurn {
        run_id: run_id.to_owned(),
        state,
        error,
        ..LatestTurn::default()
    }
}

pub fn running_subagents(session: &Session, running: bool) -> u32 {
    let mut seen_native = HashSet::new();
    let mut claimed_calls = HashSet::new();
    let mut count = 0usize;
    for agent in &session.native_agents {
        for call_id in &agent.source_call_ids {
            claimed_calls.insert(call_id.as_str());
        }
        if seen_native.insert(agent.id.as_str()) && native_agent_is_running(agent) {
            count += 1;
        }
    }
    let working = running || !session.background_tasks.is_empty();
    let start = last_turn_block(&session.blocks).unwrap_or(0);
    count += session
        .blocks
        .iter()
        .enumerate()
        .filter(|(index, block)| {
            matches!(&***block, Block::Tool(tool)
                if delegates(tool)
                    && still_open(tool)
                    && tool
                        .call_id
                        .as_deref()
                        .is_none_or(|call_id| !claimed_calls.contains(call_id))
                    && ((working && *index >= start)
                        || session.background_tasks.contains(&tool.title)))
        })
        .count();
    u32::try_from(count).unwrap_or(u32::MAX)
}

fn native_agent_is_running(agent: &NativeAgent) -> bool {
    agent.availability == NativeAvailability::Addressable
        && !agent.interactions.iter().any(|interaction| {
            matches!(
                interaction.kind,
                NativeInteractionKind::Approval | NativeInteractionKind::Question
            )
        })
        && agent.execution.as_ref().is_some_and(|execution| {
            matches!(
                execution.state,
                NativeExecutionState::Starting | NativeExecutionState::Running
            )
        })
}

fn delegates(tool: &ToolBlock) -> bool {
    if tool
        .approval
        .as_ref()
        .is_some_and(|approval| approval.decided.is_none())
    {
        return false;
    }
    if tool.agent_run.is_some() {
        return true;
    }
    let kind = tool.kind.as_deref().unwrap_or("").trim().to_lowercase();
    match kind.as_str() {
        "agent" | "task" | "subagent" => true,
        "" | "other" => {
            let first = tool
                .title
                .trim_start()
                .split(|c: char| !c.is_alphanumeric())
                .next();
            first.is_some_and(|word| {
                matches!(word.to_lowercase().as_str(), "agent" | "task" | "subagent")
            })
        }
        _ => false,
    }
}

fn still_open(tool: &ToolBlock) -> bool {
    tool.streaming
        || matches!(
            tool.status.as_deref().map(str::to_lowercase).as_deref(),
            Some("pending" | "in_progress" | "running")
        )
}

pub fn running_turn(run_id: &str) -> LatestTurn {
    LatestTurn {
        run_id: run_id.to_owned(),
        state: TurnState::Running,
        ..LatestTurn::default()
    }
}

pub fn record_turn(session: &mut Session, index: usize, mut turn: LatestTurn) -> Option<String> {
    let Block::User(user) = &*session.blocks[index] else {
        return None;
    };
    if let Some(recorded) = user
        .turn
        .as_ref()
        .filter(|recorded| recorded.run_id == turn.run_id)
    {
        turn.dispatched_at = turn.dispatched_at.or(recorded.dispatched_at);
        turn.accepted_at = turn.accepted_at.or(recorded.accepted_at);
        turn.provenance = turn
            .provenance
            .take()
            .or_else(|| recorded.provenance.clone());
        turn.stopped_by = turn
            .stopped_by
            .take()
            .or_else(|| recorded.stopped_by.clone());
        turn.started_at = turn.started_at.or(recorded.started_at);
        turn.ended_at = turn.ended_at.or(recorded.ended_at);
        turn.quota = turn.quota.take().or_else(|| recorded.quota.clone());
    }
    if matches!(
        turn.state,
        TurnState::Settled | TurnState::Failed | TurnState::Interrupted
    ) {
        turn.stopped_by = None;
    }
    if user.turn.as_ref() == Some(&turn) {
        return None;
    }
    let Block::User(user) = Arc::make_mut(&mut session.blocks[index]) else {
        return None;
    };
    user.turn = Some(turn);
    Some(user.id.clone())
}

pub fn starts_turn(user: &UserBlock) -> bool {
    !user.draft && user.started_at.is_some()
}

#[cfg(test)]
mod tests {
    use minicode_integrations::claude;
    use minicode_protocol::sessions::{AgentRun, RequestId, ToolApproval};

    use super::*;
    use crate::session::test_session;

    fn user(id: &str) -> Block {
        Block::User(UserBlock {
            id: id.into(),
            started_at: Some(1),
            turn: Some(running_turn(id)),
            ..UserBlock::default()
        })
    }

    fn tool(id: &str, kind: &str, title: &str, status: &str) -> Block {
        Block::Tool(ToolBlock {
            id: id.into(),
            call_id: Some(id.into()),
            title: title.into(),
            kind: Some(kind.into()),
            status: Some(status.into()),
            detail: None,
            preview: None,
            background: false,
            streaming: false,
            approval: None,
            agent_run: None,
        })
    }

    #[test]
    fn counts_the_latest_turns_open_delegated_runs() {
        let waiting = match tool("w", "task", "Task: wait", "pending") {
            Block::Tool(tool) => Block::Tool(ToolBlock {
                approval: Some(ToolApproval {
                    request_id: RequestId("1".into()),
                    decided: None,
                }),
                ..tool
            }),
            _ => unreachable!(),
        };
        let trail = match tool("r", "read", "Read", "in_progress") {
            Block::Tool(tool) => Block::Tool(ToolBlock {
                agent_run: Some(AgentRun {
                    name: "Scout".into(),
                    ..AgentRun::default()
                }),
                ..tool
            }),
            _ => unreachable!(),
        };
        let session = test_session(
            claude::ID,
            "/repo",
            vec![
                user("u1"),
                tool("old", "task", "Task: old", "in_progress"),
                user("u2"),
                tool("a", "task", "Task: audit", "in_progress"),
                tool("b", "other", "Agent: scout", "pending"),
                tool("done", "subagent", "Subagent", "completed"),
                tool("sh", "execute", "npm test", "in_progress"),
                waiting,
                trail,
            ],
        );
        assert_eq!(running_subagents(&session, true), 3);
    }

    #[test]
    fn counts_none_once_the_session_stopped() {
        let mut session = test_session(
            claude::ID,
            "/repo",
            vec![user("u"), tool("a", "task", "Task: audit", "in_progress")],
        );
        assert_eq!(running_subagents(&session, false), 0);
        session.background_tasks = vec!["Task: audit".into()];
        assert_eq!(running_subagents(&session, false), 1);
    }

    #[test]
    fn counts_an_earlier_turns_run_only_while_listed_as_background_work() {
        let mut session = test_session(
            claude::ID,
            "/repo",
            vec![
                user("u1"),
                tool("bg", "agent", "Audit", "in_progress"),
                tool("lost", "agent", "Scout", "in_progress"),
                user("u2"),
            ],
        );
        assert_eq!(running_subagents(&session, true), 0);
        session.background_tasks = vec!["Audit".into()];
        assert_eq!(running_subagents(&session, true), 1);
    }

    #[test]
    fn counts_distinct_running_native_agents_excludes_waits_and_avoids_double_counting_source_calls()
     {
        use minicode_protocol::sessions::{
            NativeControlProfile, NativeExecution, NativeInteraction,
        };

        let native = |id: &str,
                      source_call_ids: Vec<&str>,
                      availability: NativeAvailability,
                      state: NativeExecutionState,
                      interactions: Vec<NativeInteraction>| NativeAgent {
            id: id.into(),
            parent_agent_id: None,
            source_call_ids: source_call_ids.into_iter().map(str::to_owned).collect(),
            name: format!("Agent {id}"),
            agent_type: None,
            model: None,
            effort: None,
            profile: NativeControlProfile::StopOnly,
            availability,
            execution: Some(NativeExecution {
                id: format!("exec-{id}"),
                state,
                started_at: Some(10),
                ended_at: None,
                stopped_by: None,
            }),
            interactions,
            last_operation: None,
        };

        let mut session = test_session(
            claude::ID,
            "/repo",
            vec![user("u1"), tool("call-1", "agent", "Spawn", "in_progress")],
        );
        session.native_agents = vec![
            native(
                "na-1",
                vec!["call-1"],
                NativeAvailability::Addressable,
                NativeExecutionState::Running,
                Vec::new(),
            ),
            native(
                "na-2",
                vec!["call-1"],
                NativeAvailability::Addressable,
                NativeExecutionState::Running,
                Vec::new(),
            ),
            native(
                "na-2",
                vec!["call-1"],
                NativeAvailability::Addressable,
                NativeExecutionState::Running,
                Vec::new(),
            ),
        ];
        assert_eq!(running_subagents(&session, true), 2);
        assert_eq!(running_subagents(&session, false), 2);

        session.native_agents = vec![
            native(
                "na-1",
                vec!["call-1"],
                NativeAvailability::Addressable,
                NativeExecutionState::Running,
                Vec::new(),
            ),
            native(
                "na-2",
                vec!["call-1"],
                NativeAvailability::Addressable,
                NativeExecutionState::Running,
                vec![NativeInteraction {
                    request_id: RequestId("req-1".into()),
                    kind: NativeInteractionKind::Approval,
                    title: "Run shell".into(),
                    command: None,
                    questions: Vec::new(),
                    execution_id: "exec-na-2".into(),
                }],
            ),
        ];
        assert_eq!(running_subagents(&session, true), 1);

        session.native_agents = vec![
            native(
                "na-wait",
                vec!["call-1"],
                NativeAvailability::Addressable,
                NativeExecutionState::Waiting,
                Vec::new(),
            ),
            native(
                "na-gone",
                vec!["call-1"],
                NativeAvailability::ProcessGone,
                NativeExecutionState::Running,
                Vec::new(),
            ),
        ];
        assert_eq!(running_subagents(&session, true), 0);

        session.blocks.push(Arc::new(tool(
            "call-2",
            "task",
            "Task: audit",
            "in_progress",
        )));
        session.native_agents = vec![
            native(
                "na-1",
                vec!["call-1"],
                NativeAvailability::Addressable,
                NativeExecutionState::Running,
                Vec::new(),
            ),
            native(
                "na-detached",
                Vec::new(),
                NativeAvailability::Addressable,
                NativeExecutionState::Starting,
                Vec::new(),
            ),
        ];
        assert_eq!(running_subagents(&session, true), 3);
        assert_eq!(running_subagents(&session, false), 2);
    }
}
