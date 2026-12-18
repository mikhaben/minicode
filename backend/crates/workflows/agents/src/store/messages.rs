use super::*;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Outcome {
    pub message: AgentMessage,
    pub task: Option<RequestRef>,
    pub exchange: Option<String>,
}

impl Outcome {
    pub(crate) fn addressed(&self, watcher: &str) -> AgentMessage {
        let mut sent = self.message.clone();
        sent.to = watcher.to_owned();
        let mine = self
            .task
            .as_ref()
            .filter(|task| task.sender_session_id == watcher);
        if let Some(task) = mine {
            sent.generation = task.generation;
            sent.request_id = Some(task.request_id.clone());
            sent.exchange_id.clone_from(&task.exchange_id);
        }
        let mut lines: Vec<String> = Vec::new();
        let from = self.message.from.as_str();
        let started = self.message.origin.as_ref().map(|actor| actor.kind);
        let attention = self.message.kind == AgentMessageKind::Attention;
        match (started, &self.task) {
            (Some(ActorKind::User | ActorKind::Automation), None) => {
                let who = if started == Some(ActorKind::User) {
                    "the user"
                } else {
                    "its automation"
                };
                lines.push(if attention {
                    format!(
                        "This waits in a turn {who} started in session {from}, not on a task of \
                         yours."
                    )
                } else {
                    format!(
                        "Session {from} {} a turn {who} started there. This is {}'s exchange \
                         with it, not the result of a task of yours.",
                        ended_verb(self.message.status),
                        if who == "the user" {
                            "the user"
                        } else {
                            "the automation"
                        }
                    )
                });
            }
            (_, Some(task)) if mine.is_none() => lines.push(format!(
                "This turn worked on task {} from session {}.",
                task.request_id, task.sender_session_id
            )),
            _ => {}
        }
        if self.message.stopped_by.as_ref().is_some_and(Actor::is_user) {
            lines.push(format!("The user stopped session {from}'s turn."));
        }
        if !lines.is_empty() {
            let mut body = lines.join(" ");
            if !sent.body.is_empty() {
                body.push_str("\n\n");
                body.push_str(&sent.body);
            }
            sent.body = body;
        }
        sent
    }
}

pub(super) fn ended_verb(status: Option<AgentMessageStatus>) -> &'static str {
    match status {
        Some(AgentMessageStatus::Failed) => "failed in",
        Some(AgentMessageStatus::Stopped) => "stopped in",
        Some(AgentMessageStatus::Interrupted) => "was interrupted in",
        _ => "finished",
    }
}

pub(crate) fn turn_record<'a>(value: &'a HostSession, anchor: &str) -> Option<&'a TurnRecord> {
    turn_input(value, anchor)?.turn.as_ref()
}

fn turn_input<'a>(
    value: &'a HostSession,
    anchor: &str,
) -> Option<&'a minicode_protocol::sessions::UserBlock> {
    value
        .session
        .blocks
        .iter()
        .find(|block| block.id() == anchor)
        .and_then(|block| match &**block {
            Block::User(user) => Some(user),
            _ => None,
        })
}

pub(crate) fn exchange_of(value: &HostSession, anchor: &str) -> Option<String> {
    turn_record(value, anchor)
        .and_then(|turn| turn.provenance.as_ref())
        .map(|provenance| provenance.exchange_id.clone())
}

pub(super) fn interim_body(
    from: &str,
    request: Option<&str>,
    starter: Option<&Actor>,
    body: &str,
) -> String {
    let task = match request {
        Some(request) => format!(" for your task {request}"),
        None => String::new(),
    };
    let started = match starter.map(|actor| (actor.kind, actor)) {
        Some((ActorKind::User, _)) => "the user started a separate turn in it".to_owned(),
        Some((ActorKind::Agent, actor)) => format!(
            "session {} started a separate turn in it",
            actor.session_id.as_deref().unwrap_or("unknown")
        ),
        Some((ActorKind::Automation, actor)) => match &actor.automation_id {
            Some(automation) => format!("automation {automation} started a separate turn in it"),
            None => "an automation started a separate turn in it".to_owned(),
        },
        Some((ActorKind::Daemon, _)) => "Minicode started a separate turn in it".to_owned(),
        Some((ActorKind::Unknown, _)) | None => "a separate turn started in it".to_owned(),
    };
    format!(
        "Interim result from session {from}{task}: {started} before this result was \
         delivered. This snapshot doesn't mean its subtree has finished.\n\n{body}"
    )
}

pub(super) fn message_notice(from: &str, text: &str, steered: bool) -> String {
    let reached = if steered {
        "It was admitted to the turn running there."
    } else {
        "It started a turn of the user's there."
    };
    format!(
        "The user sent a message directly to session {from}. {reached} This is the user's \
         exchange with it, not a reply to a task of yours; its outcome follows.\n\nThe user \
         wrote:\n{text}"
    )
}

pub(super) fn edited_notice(to: &str, request: Option<&str>) -> String {
    let yours = request.map_or_else(
        || "your message".to_owned(),
        |request| format!("your message {request}"),
    );
    format!(
        "The user edited their turn in session {to}; {yours}, which reached that turn, was \
         removed with it and wasn't sent again."
    )
}

pub(super) fn tombstone_notice(from: &str, actor: &Actor, affected: u32, captured: bool) -> String {
    let who = match actor.kind {
        ActorKind::User => "The user".to_owned(),
        ActorKind::Agent => format!(
            "Session {}",
            actor.session_id.as_deref().unwrap_or("unknown")
        ),
        _ => "Minicode".to_owned(),
    };
    let below = match affected {
        0 => String::new(),
        1 => " and the attached session below it".to_owned(),
        n => format!(" and the {n} attached sessions below it"),
    };
    let them = if affected == 0 { "It" } else { "They" };
    let history = if captured {
        " What it reported before its deletion and you hadn't received follows, as history."
    } else {
        ""
    };
    format!("{who} deleted session {from}{below}. {them} can't receive more work.{history}")
}

pub(super) fn setting_name(change: &SettingChange) -> String {
    match change.kind {
        SettingKind::Model => "model".to_owned(),
        SettingKind::ModelSetting => change.key.clone().unwrap_or_else(|| "setting".to_owned()),
        SettingKind::RuntimeMode => "runtime mode".to_owned(),
        SettingKind::Harness => "harness".to_owned(),
        SettingKind::Unknown => "setting".to_owned(),
    }
}

pub(super) fn configure_notice(from: &str, setting: &str, change: &SettingChange) -> String {
    let value = |value: &Option<String>| value.as_deref().unwrap_or("its default").to_owned();
    format!(
        "The user changed session {from}'s {setting} from {} to {}. It applies from that \
         session's next turn; a turn it runs now goes on unchanged.",
        value(&change.from),
        value(&change.to)
    )
}

pub(super) fn native_stop_notice(name: &str, agent_id: &str) -> String {
    format!(
        "The user stopped your subagent {name} ({agent_id}). It won't report back, so don't wait \
         for its result."
    )
}

pub(super) fn archive_notice(from: &str, archived: bool, affected: u32) -> String {
    let verb = if archived { "archived" } else { "unarchived" };
    let below = match affected {
        0 => String::new(),
        1 => " and the attached session below it".to_owned(),
        n => format!(" and the {n} attached sessions below it"),
    };
    format!(
        "The user {verb} session {from}{below}. This changed their archive state, not what they \
         run."
    )
}

pub(super) fn discard_notice(to: &str, request: Option<&str>, uncertain: bool) -> String {
    let yours = request.map_or_else(
        || "your queued message".to_owned(),
        |request| format!("your queued message {request}"),
    );
    if uncertain {
        format!(
            "The user discarded the queue entry for {yours} to session {to}. Whether session \
             {to} already received it is unknown."
        )
    } else {
        format!("The user discarded {yours} to session {to} before it was delivered.")
    }
}

fn follows_unassigned_turn(value: &HostSession, anchor: &str) -> bool {
    let blocks = &value.session.blocks;
    let Some(at) = blocks.iter().rposition(|block| block.id() == anchor) else {
        return false;
    };
    minicode_transcript::turns::since_reset(&blocks[..at])
        .iter()
        .rev()
        .find_map(|block| {
            let Block::User(user) = &**block else {
                return None;
            };
            if user.wake.is_some() || !minicode_transcript::turns::starts_turn(user) {
                return None;
            }
            Some(
                user.turn
                    .as_ref()
                    .and_then(|turn| turn.provenance.as_ref())
                    .is_some_and(|p| p.task.is_none() && p.initiated_by.kind == ActorKind::User),
            )
        })
        .unwrap_or(false)
}

pub(crate) fn outcome_message(value: &HostSession, anchor: &str, state: TurnState) -> Outcome {
    let mut replies: Vec<String> = Vec::new();
    let mut replied = false;
    let mut after_tool = false;
    let mut error: Option<String> = None;
    let mut has_alert = false;
    let present = value
        .session
        .blocks
        .iter()
        .any(|block| block.id() == anchor);
    for block in value.session.blocks.iter().rev() {
        if block.id() == anchor || (!present && !matches!(&**block, Block::System(_))) {
            break;
        }
        if let Block::System(line) = &**block {
            has_alert |= line.notice.is_some()
                || line.auth_required
                || line.start_timed_out
                || line.interjection.as_ref().is_some_and(|message| {
                    message.severity != Some(minicode_protocol::sessions::InterjectionSeverity::Nit)
                });
        }
        match &**block {
            Block::Assistant(assistant) if !replied && !assistant.text.trim().is_empty() => {
                replies.insert(0, assistant.text.trim().to_owned());
                replied = after_tool;
            }
            Block::Tool(_) => {
                after_tool = true;
                replied = !replies.is_empty();
            }
            Block::System(system)
                if error.is_none()
                    && system.question_answer.is_none()
                    && !system.text.trim().is_empty()
                    && (system.notice == Some(NoticeKind::Error)
                        || (state == TurnState::Failed && system.notice.is_none())) =>
            {
                error = Some(system.text.trim().to_owned());
            }
            _ => {}
        }
    }
    let result = replies.join("\n\n");
    let length = result.chars().count();
    let mut reply: String = result.chars().take(OUTCOME_CHARS).collect();
    if length > OUTCOME_CHARS {
        reply.push_str(&format!(
            "\n\n[cut: outcome_chars={OUTCOME_CHARS}, the reply has {length}; write long reports \
             with minicode-cli artifacts write and name the id]"
        ));
    }
    let body = [error.unwrap_or_default(), reply]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    let input = turn_input(value, anchor);
    let record = input.and_then(|user| user.turn.as_ref());
    let provenance = record.and_then(|turn| turn.provenance.as_ref());
    let stopped_by = record
        .and_then(|turn| turn.stopped_by.as_deref().cloned())
        .filter(|_| state == TurnState::Stopped);
    let background = input
        .and_then(|user| user.wake.as_ref())
        .is_some_and(|wake| wake.reason == minicode_protocol::sessions::WakeReason::Background);
    let routine = background
        && minicode_sessions::agents::is_background_wake_command(anchor)
        && state == TurnState::Settled
        && !has_alert
        && provenance.is_some_and(|p| p.initiated_by.kind == ActorKind::Daemon && p.task.is_none())
        && record.is_some_and(|turn| {
            turn.state == state
                && turn.error.is_none()
                && turn.quota.is_none()
                && turn.fallback.is_none()
        })
        && value.session.usage_limit.is_none()
        && !minicode_transcript::session::session_needs_input(&value.session)
        && (!value.session.background_tasks.is_empty() || follows_unassigned_turn(value, anchor));
    let policy = (routine || stopped_by.as_ref().is_some_and(Actor::is_user))
        .then_some(DeliveryPolicy::Passive);
    Outcome {
        message: AgentMessage {
            version: 1,
            kind: AgentMessageKind::Outcome,
            attempt_id: record.map(|turn| turn.run_id.clone()),
            quota: record.and_then(|turn| turn.quota.clone()),
            from: value.session.id.clone(),
            delivery_id: Some(format!("{}:{anchor}:outcome", value.session.id)),
            status: Some(match state {
                TurnState::Failed => AgentMessageStatus::Failed,
                TurnState::Stopped => AgentMessageStatus::Stopped,
                TurnState::Interrupted => AgentMessageStatus::Interrupted,
                _ => AgentMessageStatus::Settled,
            }),
            truncated: length > OUTCOME_CHARS,
            body,
            origin: Some(
                provenance
                    .map(|provenance| provenance.initiated_by.clone())
                    .unwrap_or_else(Actor::unknown),
            ),
            stopped_by,
            policy,
            ..AgentMessage::default()
        },
        task: provenance.and_then(|provenance| provenance.task.clone()),
        exchange: provenance.map(|provenance| provenance.exchange_id.clone()),
    }
}

pub(crate) fn attention_message(
    value: &HostSession,
    key: &str,
    pending: &PendingInteraction,
) -> Outcome {
    let id = value.session.id.as_str();
    let needs = match pending.kind {
        InteractionKind::Approval => "an approval",
        InteractionKind::Question => "a question",
    };
    let detail: String = pending
        .detail
        .chars()
        .take(ATTENTION_DETAIL_CHARS)
        .collect();
    let questions = match pending.kind {
        InteractionKind::Question => value
            .session
            .pending_question
            .as_ref()
            .map(|question| serde_json::to_string(&question.questions).unwrap_or_default())
            .unwrap_or_default(),
        InteractionKind::Approval => String::new(),
    };
    let body = [
        format!("Waiting for the user to answer {needs}: {}", pending.label),
        detail,
        questions,
        "Only the user can answer it, in Minicode. Keep working, or wait for this session's \
         outcome."
            .to_owned(),
    ]
    .into_iter()
    .filter(|line| !line.is_empty())
    .collect::<Vec<_>>()
    .join("\n");
    let provenance =
        minicode_transcript::turns::last_turn_block(&value.session.blocks).and_then(|index| {
            match &*value.session.blocks[index] {
                Block::User(user) => user.turn.as_ref()?.provenance.clone(),
                _ => None,
            }
        });
    Outcome {
        message: AgentMessage {
            version: 1,
            kind: AgentMessageKind::Attention,
            from: id.to_owned(),
            delivery_id: Some(format!("{id}:attention:{key}")),
            status: Some(match pending.kind {
                InteractionKind::Approval => AgentMessageStatus::Approval,
                InteractionKind::Question => AgentMessageStatus::Question,
            }),
            truncated: pending.detail.chars().count() > ATTENTION_DETAIL_CHARS,
            body,
            origin: Some(
                provenance
                    .as_ref()
                    .map(|provenance| provenance.initiated_by.clone())
                    .unwrap_or_else(Actor::unknown),
            ),
            ..AgentMessage::default()
        },
        task: provenance
            .as_ref()
            .and_then(|provenance| provenance.task.clone()),
        exchange: provenance.map(|provenance| provenance.exchange_id),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use minicode_protocol::sessions::{
        Block, HostSession, QuestionAnswer, QuestionAnswerItem, RuntimeMode, Session,
        SessionStatus, SystemBlock, TurnState, UserBlock,
    };
    use minicode_protocol::{AppId, HarnessId};

    use super::outcome_message;

    #[test]
    fn failed_turn_outcome_ignores_question_answer_system_block() {
        let value = HostSession {
            project_id: "p1".to_owned(),
            app: AppId::MINICODE,
            attributes: Default::default(),
            revision: 1,
            run_id: Some("r1".to_owned()),
            status: SessionStatus::Idle,
            objectives: Vec::new(),
            created_at: 1,
            updated_at: 2,
            archived: false,
            archived_at: None,
            archived_by: None,
            seen_at: None,
            checkpoint: None,
            auto_worktree_branch: None,
            agent_mode: None,
            session: Session {
                id: "child-1".to_owned(),
                harness: HarnessId::new("claude"),
                model: "claude:sonnet-5".to_owned(),
                model_settings: BTreeMap::new(),
                runtime_mode: RuntimeMode::Supervised,
                title: "child".to_owned(),
                cwd: "/repo".to_owned(),
                busy: false,
                background_tasks: Vec::new(),
                background_agents: 0,
                native_agents: Vec::new(),
                provider_retry: None,
                pending_agent_messages: Vec::new(),
                queued_messages: Vec::new(),
                sending: Vec::new(),
                queue_status: None,
                queue_pause: None,
                uncertain_queue_ids: Vec::new(),
                editing_queued_message_id: None,
                usage_limit: None,
                provider_session_id: None,
                provider_transcript: None,
                handoff: None,
                context: None,
                linked_work_item: None,
                pending_question: None,
                branch: None,
                worktree_cwd: None,
                workspace_mode: None,
                worktree_base: None,
                worktree_removed: false,
                automation_id: None,
                inbox_ask: None,
                parent_session_id: Some("parent-1".to_owned()),
                fallback_disabled: false,
                fallback_models: Vec::new(),
                blocks: vec![
                    Arc::new(Block::User(UserBlock {
                        id: "u1".to_owned(),
                        text: "Do work".to_owned(),
                        ..UserBlock::default()
                    })),
                    Arc::new(Block::System(SystemBlock {
                        id: "qa-1".to_owned(),
                        text: "Answered question".to_owned(),
                        notice: None,
                        interjection: None,
                        auth_required: false,
                        start_timed_out: false,
                        question_answer: Some(QuestionAnswer {
                            title: None,
                            agent_id: None,
                            agent_name: None,
                            answered_at: 100,
                            items: vec![QuestionAnswerItem {
                                header: None,
                                prompt: "Proceed?".to_owned(),
                                selected: vec!["Yes".to_owned()],
                                custom: None,
                                files: Vec::new(),
                            }],
                        }),
                    })),
                ],
            },
        };
        let outcome = outcome_message(&value, "u1", TurnState::Failed);
        assert!(
            !outcome.message.body.contains("Answered question"),
            "{:?}",
            outcome.message.body
        );
    }
}
