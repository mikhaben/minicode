use std::collections::BTreeSet;
use std::sync::Arc;

use minicode_protocol::sessions::{
    Actor, AgentMessage, AgentMessageKind, Block, CompactionOrigin, DeliveryPolicy, RequestRef,
    Session, TurnProvenance, UserBlock,
};
use minicode_transcript::turns::last_turn_block;

use crate::decide::CommandContext;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Continues {
    No,
    Previous,
}

pub(crate) fn primary_message(messages: &[AgentMessage]) -> Option<&AgentMessage> {
    messages
        .iter()
        .find(|message| message.policy != Some(DeliveryPolicy::Passive))
        .or_else(|| messages.first())
}

pub(crate) fn input_actor(session: &Session, user: &UserBlock, ctx: &CommandContext) -> Actor {
    if user.wake.is_some()
        || user
            .compaction
            .as_ref()
            .is_some_and(|compaction| compaction.origin == CompactionOrigin::Automatic)
    {
        return Actor::daemon();
    }
    if let Some(actor) = &ctx.queued_actor {
        return actor.clone();
    }
    if let Some(message) = primary_message(&user.agent_messages) {
        return sender(message);
    }
    if !ctx.user_origin {
        return Actor::daemon();
    }
    let launched = ctx.client.is_none()
        && ctx.sending_id.is_none()
        && ctx.queued_message_id.is_none()
        && ctx.grant.is_none();
    match session.automation_id.as_deref() {
        Some(automation) if launched => Actor::automation(automation),
        _ => Actor::user(),
    }
}

pub(crate) fn sender(message: &AgentMessage) -> Actor {
    if message.job.is_some() {
        return Actor::daemon();
    }
    match &message.automation {
        Some(automation) => Actor::automation(&automation.id),
        None => Actor::agent(&message.from),
    }
}

pub(crate) fn turn_provenance(
    session: &Session,
    index: usize,
    actor: Actor,
    continues: Continues,
) -> TurnProvenance {
    let blocks = &session.blocks;
    let own = blocks[index].id().to_owned();
    let Block::User(user) = &*blocks[index] else {
        return started(actor, own, None);
    };
    let is_task_message = |message: &&AgentMessage| {
        matches!(
            message.kind,
            AgentMessageKind::Task | AgentMessageKind::Message
        )
    };
    let task = user
        .agent_messages
        .iter()
        .find(|message| message.policy != Some(DeliveryPolicy::Passive) && is_task_message(message))
        .or_else(|| user.agent_messages.iter().find(is_task_message));
    if let Some(task) = task {
        let request = task.request_id.as_ref().map(|request_id| RequestRef {
            sender_session_id: task.from.clone(),
            request_id: request_id.clone(),
            generation: task.generation,
            exchange_id: task.exchange_id.clone(),
        });
        return started(actor, own, request);
    }
    let continued = match continues {
        Continues::Previous => previous(blocks, index),
        Continues::No => answered_exchange(session, user),
    };
    match continued {
        Some(continued) => TurnProvenance {
            initiated_by: actor,
            exchange_id: continued.exchange_id.clone(),
            task: continued.task.clone(),
        },
        None => started(actor, own, None),
    }
}

fn started(actor: Actor, exchange_id: String, task: Option<RequestRef>) -> TurnProvenance {
    TurnProvenance {
        initiated_by: actor,
        exchange_id,
        task,
    }
}

fn previous(blocks: &[Arc<Block>], index: usize) -> Option<&TurnProvenance> {
    turn_record(&blocks[last_turn_block(&blocks[..index])?])
}

fn turn_record(block: &Block) -> Option<&TurnProvenance> {
    match block {
        Block::User(user) => user.turn.as_ref()?.provenance.as_deref(),
        _ => None,
    }
}

fn answered_exchange<'a>(session: &'a Session, user: &UserBlock) -> Option<&'a TurnProvenance> {
    let exchanges: BTreeSet<&str> = user
        .agent_messages
        .iter()
        .filter(|message| {
            message.to == session.id
                && (message.coordination == Some(minicode_protocol::sessions::Coordination::Answer)
                    || matches!(
                        message.kind,
                        AgentMessageKind::Outcome | AgentMessageKind::Attention
                    ))
        })
        .filter_map(|message| message.exchange_id.as_deref())
        .collect();
    let [exchange] = exchanges.into_iter().collect::<Vec<_>>()[..] else {
        return None;
    };
    session
        .blocks
        .iter()
        .find(|block| block.id() == exchange)
        .and_then(|block| turn_record(block))
        .filter(|record| record.exchange_id == exchange)
}

#[cfg(test)]
mod tests {
    use minicode_kernel::CommandId;
    use minicode_protocol::AppId;
    use minicode_protocol::sessions::{AutomationSender, LatestTurn, Wake, WakeReason};

    use super::*;

    fn session(blocks: Vec<Block>) -> Session {
        let mut session: Session = serde_json::from_value(serde_json::json!({
            "id": "child", "harness": "claude", "model": "claude:sonnet-5", "modelSettings": {},
            "runtimeMode": "supervised", "title": "", "cwd": "/repo",
        }))
        .unwrap();
        session.blocks = blocks.into_iter().map(Arc::new).collect();
        session
    }

    fn turn(id: &str, provenance: Option<TurnProvenance>) -> UserBlock {
        UserBlock {
            id: id.into(),
            started_at: Some(1),
            turn: Some(LatestTurn {
                run_id: format!("run-{id}"),
                provenance: provenance.map(Box::new),
                ..LatestTurn::default()
            }),
            ..UserBlock::default()
        }
    }

    fn task_message(kind: AgentMessageKind, request: &str) -> AgentMessage {
        AgentMessage {
            version: 1,
            kind,
            from: "parent".into(),
            to: "child".into(),
            generation: Some(3),
            request_id: Some(request.into()),
            exchange_id: Some("parent-turn".into()),
            body: "Fix it".into(),
            ..AgentMessage::default()
        }
    }

    fn task_provenance() -> TurnProvenance {
        TurnProvenance {
            initiated_by: Actor::agent("parent"),
            exchange_id: "u1".into(),
            task: Some(RequestRef {
                sender_session_id: "parent".into(),
                request_id: "task-1".into(),
                generation: Some(3),
                exchange_id: Some("parent-turn".into()),
            }),
        }
    }

    fn user_ctx() -> CommandContext {
        CommandContext {
            user_origin: true,
            ..CommandContext::system(CommandId("c".into()), AppId::MINICODE)
        }
    }

    #[test]
    fn provenance_names_each_inputs_sender() {
        let mut plain = session(Vec::new());
        let typed = UserBlock::default();
        assert_eq!(input_actor(&plain, &typed, &user_ctx()), Actor::user());
        let agent = UserBlock {
            agent_messages: vec![task_message(AgentMessageKind::Task, "t")],
            ..UserBlock::default()
        };
        let system = CommandContext::system(CommandId("c".into()), AppId::MINICODE);
        assert_eq!(input_actor(&plain, &agent, &system), Actor::agent("parent"));
        let woke = UserBlock {
            wake: Some(Wake {
                reason: WakeReason::Background,
                summary: None,
            }),
            ..UserBlock::default()
        };
        assert_eq!(input_actor(&plain, &woke, &system), Actor::daemon());
        assert_eq!(input_actor(&plain, &typed, &system), Actor::daemon());
        plain.automation_id = Some("nightly".into());
        assert_eq!(
            input_actor(&plain, &typed, &user_ctx()),
            Actor::automation("nightly")
        );
        let undone = CommandContext {
            sending_id: Some("held".into()),
            ..user_ctx()
        };
        assert_eq!(input_actor(&plain, &typed, &undone), Actor::user());
    }

    #[test]
    fn an_automations_message_is_the_automations_input() {
        let message = AgentMessage {
            version: 1,
            kind: AgentMessageKind::Message,
            from: "child".into(),
            to: "child".into(),
            origin: Some(Actor::automation("nightly")),
            automation: Some(AutomationSender {
                id: "nightly".into(),
                name: "Nightly".into(),
            }),
            body: "Check".into(),
            ..AgentMessage::default()
        };
        let user = UserBlock {
            agent_messages: vec![message],
            ..turn("u1", None)
        };
        let system = CommandContext::system(CommandId("c".into()), AppId::MINICODE);
        let actor = input_actor(&session(Vec::new()), &user, &system);
        assert_eq!(actor, Actor::automation("nightly"));
        let provenance = turn_provenance(
            &session(vec![Block::User(user)]),
            0,
            actor.clone(),
            Continues::No,
        );
        assert_eq!(provenance.initiated_by, actor);
        assert_eq!(provenance.task, None);
        assert_eq!(provenance.exchange_id, "u1");
    }

    #[test]
    fn provenance_ties_a_turn_to_its_task_only_on_evidence() {
        let first = UserBlock {
            agent_messages: vec![task_message(AgentMessageKind::Task, "task-1")],
            ..turn("u1", Some(task_provenance()))
        };
        let child = session(vec![
            Block::User(first.clone()),
            Block::User(turn("u2", None)),
        ]);
        let user = turn_provenance(&child, 1, Actor::user(), Continues::No);
        assert_eq!(
            (user.exchange_id.as_str(), user.task),
            ("u2", None),
            "a user's turn answers no task"
        );
        let task = turn_provenance(
            &session(vec![Block::User(first.clone())]),
            0,
            Actor::agent("parent"),
            Continues::No,
        );
        assert_eq!(task, task_provenance());
        let wake = turn_provenance(&child, 1, Actor::daemon(), Continues::Previous);
        assert_eq!(
            (wake.exchange_id.as_str(), wake.task),
            ("u1", task_provenance().task)
        );
        let steered = session(vec![
            Block::User(first),
            Block::User(turn("u2", None)),
            Block::User(UserBlock {
                agent_messages: vec![task_message(AgentMessageKind::Message, "task-2")],
                ..UserBlock::default()
            }),
        ]);
        let user = turn_provenance(&steered, 1, Actor::user(), Continues::No);
        assert_eq!(user.task, None);
    }

    #[test]
    fn provenance_continues_the_one_exchange_a_reports_turn_answers() {
        let report = |exchange: &str| AgentMessage {
            version: 1,
            kind: AgentMessageKind::Outcome,
            from: "grandchild".into(),
            to: "child".into(),
            exchange_id: Some(exchange.into()),
            ..AgentMessage::default()
        };
        let reports = |messages: Vec<AgentMessage>| UserBlock {
            agent_messages: messages,
            ..turn("u3", None)
        };
        let user_turn = TurnProvenance {
            initiated_by: Actor::user(),
            exchange_id: "u2".into(),
            task: None,
        };
        let child = |last: UserBlock| {
            session(vec![
                Block::User(turn("u1", Some(task_provenance()))),
                Block::User(turn("u2", Some(user_turn.clone()))),
                Block::User(last),
            ])
        };
        let one = child(reports(vec![report("u1"), report("u1")]));
        let continued = turn_provenance(&one, 2, Actor::agent("grandchild"), Continues::No);
        assert_eq!(
            (continued.exchange_id.as_str(), continued.task),
            ("u1", task_provenance().task)
        );
        let two = child(reports(vec![report("u1"), report("u2")]));
        let unknown = turn_provenance(&two, 2, Actor::agent("grandchild"), Continues::No);
        assert_eq!((unknown.exchange_id.as_str(), unknown.task), ("u3", None));
    }

    #[test]
    fn mixed_passive_peer_and_parent_wake_tracks_waking_actor_without_reordering() {
        let passive_peer = AgentMessage {
            version: 1,
            kind: AgentMessageKind::Message,
            coordination: Some(minicode_protocol::sessions::Coordination::Finding),
            policy: Some(minicode_protocol::sessions::DeliveryPolicy::Passive),
            from: "worker-a".into(),
            to: "worker-b".into(),
            delivery_id: Some("team:worker-a:f1".into()),
            request_id: Some("f1".into()),
            body: "Peer finding".into(),
            ..AgentMessage::default()
        };
        let parent_wake = AgentMessage {
            version: 1,
            kind: AgentMessageKind::Task,
            policy: Some(minicode_protocol::sessions::DeliveryPolicy::Wake),
            from: "parent".into(),
            to: "worker-b".into(),
            delivery_id: Some("coord:parent:w1".into()),
            request_id: Some("w1".into()),
            generation: Some(2),
            exchange_id: Some("p-turn".into()),
            body: "Parent wake".into(),
            ..AgentMessage::default()
        };
        let mixed = UserBlock {
            agent_messages: vec![passive_peer.clone(), parent_wake.clone()],
            ..turn("u1", None)
        };
        let system = CommandContext::system(CommandId("c".into()), AppId::MINICODE);
        let actor = input_actor(&session(Vec::new()), &mixed, &system);
        assert_eq!(actor, Actor::agent("parent"));
        let provenance = turn_provenance(
            &session(vec![Block::User(mixed)]),
            0,
            actor.clone(),
            Continues::No,
        );
        assert_eq!(provenance.initiated_by, Actor::agent("parent"));
        assert_eq!(
            provenance
                .task
                .as_ref()
                .map(|task| (task.sender_session_id.as_str(), task.request_id.as_str())),
            Some(("parent", "w1"))
        );

        let passive_only = UserBlock {
            agent_messages: vec![passive_peer],
            ..turn("u2", None)
        };
        assert_eq!(
            input_actor(&session(Vec::new()), &passive_only, &system),
            Actor::agent("worker-a")
        );
    }
}
