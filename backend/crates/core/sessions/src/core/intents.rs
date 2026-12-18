use std::collections::HashSet;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::idle_compaction;
use crate::command::keep_origins;
use crate::decide::{CoreState, SessionState, Turn, fields_changed, runs, start_turn};
use crate::effects::Effect;
use crate::errors::{BlockKind, SessionError};
use minicode_harness::api::Capabilities;
use minicode_protocol::sessions::{
    ActorKind, Attachment, Block, Compaction, CompactionOrigin, DeliveryPolicy, HostSession,
    MessagePresentation, QueuedMessage, Session, SessionEditLastTurnParams,
    SessionKeepQuestionOpenParams, SessionMessage, SessionSendParams, SessionStatus,
};
use minicode_transcript::apply::ChangedBlocks;
use minicode_transcript::edit_last_turn::prepare_edited_resend;
use minicode_transcript::note_prompt::compose_note_message;
use minicode_transcript::turns::{last_turn_block, recorded_turn_block};

pub(crate) const COMPACT_COMMAND: &str = "/compact";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum EditStage {
    Admitted,
    Rewound,
    Submitting,
}

impl EditStage {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            EditStage::Admitted => "admitted",
            EditStage::Rewound => "rewound",
            EditStage::Submitting => "submitting",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PendingEdit {
    pub run_id: String,
    pub tail: Vec<Arc<Block>>,
    pub message: QueuedMessage,
    pub stage: EditStage,
}

pub(crate) fn sent<'a>(
    state: &CoreState,
    session: &'a Session,
    send: &'a SessionSendParams,
) -> Result<Turn<'a>, SessionError> {
    let mut attachments = send.attachments.as_slice();
    if let Some(id) = &send.draft_block_id {
        let draft = session
            .blocks
            .iter()
            .find_map(|block| match &**block {
                Block::User(user) if user.draft && user.id == *id => Some(user),
                _ => None,
            })
            .ok_or_else(|| SessionError::BlockNotFound {
                what: BlockKind::Draft,
                id: id.clone(),
            })?;
        if !draft.attachments.is_empty() {
            attachments = &draft.attachments;
        }
    }
    let message = Message {
        text: &send.text,
        attachments,
        presentation: send.presentation.as_ref(),
        prompt: send.text.clone(),
    };
    Ok(message.turn(state, session))
}

pub(crate) fn first<'a>(
    state: &CoreState,
    session: &Session,
    message: &'a SessionMessage,
) -> Result<Turn<'a>, SessionError> {
    let message = Message {
        text: &message.text,
        attachments: &message.attachments,
        presentation: message.presentation.as_ref(),
        prompt: message.text.clone(),
    };
    Ok(message.turn(state, session))
}

pub(crate) fn compacting_turn(value: &HostSession) -> bool {
    value.status == SessionStatus::Running
        && value
            .run_id
            .as_deref()
            .and_then(|run| recorded_turn_block(&value.session.blocks, run))
            .is_some_and(|index| {
                matches!(&*value.session.blocks[index], Block::User(user)
                    if user.compaction.is_some()
                        || idle_compaction::command_is_maintenance(&user.id))
            })
}

pub(crate) fn compact(
    state: &CoreState,
    current: &SessionState,
    next: &mut HostSession,
    command_id: &str,
    now: i64,
) -> Result<(ChangedBlocks, Vec<Effect>), SessionError> {
    let session = &current.value.session;
    if current.value.status == SessionStatus::Running {
        return Err(SessionError::AlreadyRunning);
    }
    if !capabilities(state, session)?.compact {
        return Err(SessionError::Unsupported {
            reason: "compact_unsupported",
            message: format!("{} can't compact its context", session.harness.as_str()),
        });
    }
    let turn = Turn {
        text: COMPACT_COMMAND,
        attachments: &[],
        prompt: COMPACT_COMMAND.to_owned(),
        note_card: None,
        ci_context: None,
        titles: false,
        compaction: Some(Compaction {
            origin: if idle_compaction::command_is_maintenance(command_id) {
                CompactionOrigin::Automatic
            } else {
                CompactionOrigin::User
            },
        }),
        agent_messages: &[],
        wake: None,
    };
    let started = start_turn(state, Some(current), next, turn, command_id, now)?;
    if idle_compaction::command_is_maintenance(command_id) {
        next.updated_at = current.value.updated_at;
    }
    let effects = vec![
        Effect::StartRun {
            run_id: started.run_id,
            requeue: None,
            resumes_at_reset: started.resumes_at_reset,
        },
        Effect::Compact(started.input.config),
    ];
    Ok((started.changed, effects))
}

pub(crate) fn edit_last_turn(
    state: &CoreState,
    current: &SessionState,
    next: &mut HostSession,
    edit: &SessionEditLastTurnParams,
    command_id: &str,
    now: i64,
) -> Result<(ChangedBlocks, Vec<Effect>), SessionError> {
    let session = &current.value.session;
    if current.value.status == SessionStatus::Running {
        return Err(SessionError::AlreadyRunning);
    }
    let last = last_turn_block(&session.blocks).and_then(|at| match &*session.blocks[at] {
        Block::User(user) => Some(user),
        _ => None,
    });
    let started_by = last
        .and_then(|user| user.turn.as_ref()?.provenance.as_ref())
        .map(|provenance| provenance.initiated_by.kind);
    if last.is_some_and(|user| user.wake.is_some())
        || matches!(started_by, Some(ActorKind::Agent | ActorKind::Daemon))
    {
        return Err(SessionError::WakeNotEditable);
    }
    if !capabilities(state, session)?.rewind {
        return Err(SessionError::Unsupported {
            reason: "rewind_unsupported",
            message: format!("{} can't drop a turn", session.harness.as_str()),
        });
    }
    let by_turn_id = capabilities(state, session)?.rewind_by_turn_id;
    let prepared =
        prepare_edited_resend(session, by_turn_id).ok_or_else(|| SessionError::Unsupported {
            reason: "nothing_to_edit",
            message: "the last turn can't be edited".to_owned(),
        })?;
    let woke = session.blocks[prepared.blocks.len()..]
        .iter()
        .any(|block| matches!(&**block, Block::User(user) if user.wake.is_some()));
    if woke {
        return Err(SessionError::WakeNotEditable);
    }
    let original = next.session.blocks.clone();
    let tail = session.blocks[prepared.blocks.len()..].to_vec();
    let kept: Vec<Arc<Block>> = session.blocks[prepared.blocks.len()..]
        .iter()
        .filter(|block| match &***block {
            Block::User(user) => {
                user.turn.is_none()
                    && !user.agent_messages.is_empty()
                    && user
                        .agent_messages
                        .iter()
                        .all(|message| message.policy == Some(DeliveryPolicy::Passive))
            }
            _ => false,
        })
        .cloned()
        .collect();
    next.session.blocks = prepared.blocks;
    let attachments = keep_origins(
        &edit.attachments,
        last.map_or(&[], |user| &user.attachments),
    );
    let message = Message {
        text: &edit.text,
        attachments: &attachments,
        presentation: edit.presentation.as_ref(),
        prompt: edit.text.clone(),
    };
    let mut turn = Turn {
        titles: false,
        ..message.turn(state, session)
    };
    for block in &kept {
        if let Block::User(user) = &**block {
            turn.prompt = format!("{}\n\n{}", turn.prompt, user.text);
        }
    }
    let mut started = start_turn(state, Some(current), next, turn, command_id, now)?;
    for block in kept {
        started.changed.ids.push(block.id().to_owned());
        next.session.blocks.push(block);
    }
    let pending = PendingEdit {
        run_id: started.run_id.clone(),
        tail,
        message: QueuedMessage {
            id: command_id.to_owned(),
            text: edit.text.clone(),
            attachments,
            note_card: edit
                .presentation
                .as_ref()
                .and_then(|shown| shown.note_card.clone()),
            ci_context: edit
                .presentation
                .as_ref()
                .and_then(|shown| shown.ci_context.clone()),
            follow_up: None,
            ..QueuedMessage::default()
        },
        stage: EditStage::Admitted,
    };
    let effects = vec![
        Effect::StartRun {
            run_id: started.run_id,
            requeue: None,
            resumes_at_reset: started.resumes_at_reset,
        },
        Effect::Rewind {
            provider_turn_id: prepared.provider_turn_id,
            input: started.input,
            original,
            pending: Box::new(pending),
        },
    ];
    Ok((started.changed, effects))
}

pub(crate) fn keep_question_open(
    current: &SessionState,
    keep: &SessionKeepQuestionOpenParams,
) -> Result<(ChangedBlocks, Vec<Effect>), SessionError> {
    if !runs(current, &keep.run_id) {
        return Err(SessionError::StaleRun);
    }
    let question = current
        .value
        .session
        .pending_question
        .as_ref()
        .filter(|question| question.request_id == keep.request_id)
        .ok_or(SessionError::AlreadyResolved)?;
    if question.auto_resolve_at.is_none() {
        return Err(SessionError::Unsupported {
            reason: "no_timed_question",
            message: "the question has no deadline to keep it open past".to_owned(),
        });
    }
    let keep = Effect::KeepQuestionOpen {
        request: keep.request_id.clone(),
    };
    Ok((fields_changed(), vec![keep]))
}

pub(crate) fn restore_transcript(
    current: &SessionState,
    original: Vec<Arc<Block>>,
) -> SessionState {
    let mut next = current.clone();
    let kept: HashSet<&str> = current
        .value
        .session
        .blocks
        .iter()
        .map(|block| block.id())
        .collect();
    let back = original
        .iter()
        .map(|block| block.id())
        .filter(|id| !kept.contains(id))
        .map(str::to_owned)
        .collect();
    next.value.session.blocks = original;
    next.pending.merge(ChangedBlocks {
        ids: back,
        fields: true,
    });
    next
}

struct Message<'a> {
    text: &'a str,
    attachments: &'a [Attachment],
    presentation: Option<&'a MessagePresentation>,
    prompt: String,
}

impl<'a> Message<'a> {
    fn turn(self, state: &CoreState, session: &Session) -> Turn<'a> {
        let raw = raw_command(state, session, &self.prompt);
        let shown = self.presentation.filter(|_| !raw);
        let mut prompt = self.prompt;
        let note = shown.and_then(|shown| shown.note_card.as_ref());
        if let Some(note) = note {
            prompt = compose_note_message(Some(note), &prompt);
        }
        Turn {
            text: self.text,
            attachments: self.attachments,
            prompt,
            note_card: note.map(|note| note.card()),
            ci_context: shown.and_then(|shown| shown.ci_context.clone()),
            titles: true,
            compaction: None,
            agent_messages: &[],
            wake: None,
        }
    }
}

pub(crate) fn raw_command(state: &CoreState, session: &Session, prompt: &str) -> bool {
    let runs_commands = state
        .harnesses
        .get(&session.harness)
        .is_some_and(|harness| harness.capabilities.raw_slash_commands);
    let Some(command) = prompt.trim_start().strip_prefix('/') else {
        return false;
    };
    let name_end = command
        .find(|c: char| c.is_whitespace())
        .unwrap_or(command.len());
    let name = &command[..name_end];
    runs_commands && !name.is_empty() && !name.contains(['/', '\\'])
}

fn capabilities<'s>(
    state: &'s CoreState,
    session: &Session,
) -> Result<&'s Capabilities, SessionError> {
    state
        .harnesses
        .get(&session.harness)
        .map(|harness| &harness.capabilities)
        .ok_or(SessionError::HarnessUnavailable(session.harness))
}

#[cfg(test)]
mod tests {
    use minicode_integrations::{claude, codex};
    use serde_json::{Value, json};

    use super::*;
    use crate::core::fixtures::{
        admit_json, descriptor, every_capability, refused, running, state, user_block, value,
    };
    use crate::decide::{AdmitOutcome, CoreState};
    use minicode_kernel::error::ErrorCode;
    use minicode_protocol::Method;
    use minicode_protocol::sessions::{
        AssistantBlock, NoteCard, NoteComposerCard, PendingQuestion, RequestId, UserBlock,
    };
    use minicode_protocol::sessions::{
        SessionsCompact, SessionsEditLastTurn, SessionsKeepQuestionOpen, SessionsSend,
    };

    fn assistant(id: &str, text: &str) -> Block {
        Block::Assistant(AssistantBlock {
            id: id.into(),
            text: text.into(),
            streaming: false,
        })
    }

    fn last_user(value: &HostSession) -> UserBlock {
        value
            .session
            .blocks
            .iter()
            .rev()
            .find_map(|block| match &**block {
                Block::User(user) => Some(user.clone()),
                _ => None,
            })
            .expect("a user block")
    }

    fn submitted(outcome: &AdmitOutcome) -> &minicode_harness::api::TurnInput {
        outcome
            .effects
            .iter()
            .find_map(|effect| match effect {
                Effect::Submit(input) | Effect::Rewind { input, .. } => Some(input),
                _ => None,
            })
            .expect("a submit")
    }

    #[test]
    fn a_compaction_is_a_turn_shown_as_compact() {
        let draft = Block::User(UserBlock {
            draft: true,
            ..UserBlock {
                id: "draft".into(),
                text: "Later".into(),
                ..UserBlock::default()
            }
        });
        let core = state(vec![SessionState::saved(value(
            "s1",
            vec![user_block("u1", "Work"), draft],
        ))]);
        let compact = admit_json(
            &core,
            SessionsCompact::NAME,
            "compact",
            json!({ "sessionId": "s1" }),
            2_000,
        )
        .unwrap();
        let user = last_user(&compact.next);
        assert_eq!(
            (user.id.as_str(), user.text.as_str()),
            ("compact", "/compact")
        );
        assert!(
            !compact
                .next
                .session
                .blocks
                .iter()
                .any(|block| block.id() == "draft")
        );
        assert_eq!(compact.next.status, SessionStatus::Running);
        assert_eq!(
            compact.next.session.title, "claude",
            "a compaction doesn't title"
        );
        let [
            Effect::Publish,
            Effect::StartRun { .. },
            Effect::Compact(config),
        ] = compact.effects.as_slice()
        else {
            panic!("unexpected effects {:?}", compact.effects);
        };
        assert_eq!(config.model.as_deref(), Some("claude-sonnet-5"));
        assert!(compact.checks_reservation);

        let mut unable = core.clone();
        unable.harnesses.insert(
            claude::ID,
            descriptor(
                claude::ID,
                minicode_harness::api::Capabilities {
                    compact: false,
                    ..every_capability()
                },
            ),
        );
        assert_eq!(
            refused(admit_json(
                &unable,
                SessionsCompact::NAME,
                "c",
                json!({ "sessionId": "s1" }),
                2_000
            )),
            (
                ErrorCode::Unsupported,
                Some("compact_unsupported".to_owned())
            )
        );
        let (busy, _) = running("s1");
        assert_eq!(
            refused(admit_json(
                &state(vec![busy]),
                SessionsCompact::NAME,
                "c",
                json!({ "sessionId": "s1" }),
                2_000
            )),
            (ErrorCode::Busy, Some("session_running".to_owned()))
        );
    }

    #[test]
    fn an_edit_replaces_the_last_turn_after_a_rewind() {
        let turn = Block::User(UserBlock {
            provider_turn_id: Some("t1".into()),
            ..UserBlock {
                id: "original".into(),
                text: "Original".into(),
                started_at: Some(1_000),
                ..UserBlock::default()
            }
        });
        let idle = value("s1", vec![turn, assistant("a1", "Old answer")]);
        let core = state(vec![SessionState::saved(idle.clone())]);
        let edit = admit_json(
            &core,
            SessionsEditLastTurn::NAME,
            "edit",
            json!({ "sessionId": "s1", "text": "Replacement" }),
            2_000,
        )
        .unwrap();
        let ids: Vec<&str> = edit.next.session.blocks.iter().map(|b| b.id()).collect();
        assert_eq!(ids, ["edit"]);
        let [
            Effect::Publish,
            Effect::StartRun { .. },
            Effect::Rewind {
                provider_turn_id,
                input,
                original,
                ..
            },
        ] = edit.effects.as_slice()
        else {
            panic!("unexpected effects {:?}", edit.effects);
        };
        assert_eq!(provider_turn_id.as_deref(), Some("t1"));
        assert_eq!(input.text, "Replacement");
        assert_eq!(*original, idle.session.blocks);

        let (busy, _) = running("s1");
        let edit_params = json!({ "sessionId": "s1", "text": "x" });
        assert_eq!(
            refused(admit_json(
                &state(vec![busy]),
                SessionsEditLastTurn::NAME,
                "e",
                edit_params.clone(),
                2_000
            )),
            (ErrorCode::Busy, Some("session_running".to_owned()))
        );
        let mut no_rewind = core.clone();
        no_rewind.harnesses.insert(
            claude::ID,
            descriptor(
                claude::ID,
                minicode_harness::api::Capabilities {
                    rewind: false,
                    ..every_capability()
                },
            ),
        );
        assert_eq!(
            refused(admit_json(
                &no_rewind,
                SessionsEditLastTurn::NAME,
                "e",
                edit_params.clone(),
                2_000
            )),
            (
                ErrorCode::Unsupported,
                Some("rewind_unsupported".to_owned())
            )
        );
        let empty = state(vec![SessionState::saved(value("s1", Vec::new()))]);
        assert_eq!(
            refused(admit_json(
                &empty,
                SessionsEditLastTurn::NAME,
                "e",
                edit_params,
                2_000
            )),
            (ErrorCode::Unsupported, Some("nothing_to_edit".to_owned()))
        );
    }

    #[test]
    fn an_edit_keeps_the_origin_of_the_files_the_turn_had() {
        let file = |path: &str, origin: Value| {
            json!({ "path": path, "name": "f", "mimeType": "text/plain", "kind": "file",
                "size": 1, "origin": origin })
        };
        let (desk, phone) = (
            json!({ "kind": "desktop" }),
            json!({ "kind": "mobile", "deviceId": "phone" }),
        );
        let turn = Block::User(UserBlock {
            id: "original".into(),
            text: "Original".into(),
            started_at: Some(1_000),
            provider_turn_id: Some("t1".into()),
            attachments: vec![serde_json::from_value(file("/repo/a.txt", desk.clone())).unwrap()],
            ..UserBlock::default()
        });
        let core = state(vec![SessionState::saved(value(
            "s1",
            vec![turn, assistant("a1", "Old answer")],
        ))]);
        let edit = admit_json(
            &core,
            SessionsEditLastTurn::NAME,
            "edit",
            json!({ "sessionId": "s1", "text": "Replacement", "attachments": [
                file("/repo/a.txt", phone.clone()), file("/repo/b.txt", phone.clone())] }),
            2_000,
        )
        .unwrap();
        let origins: Vec<Value> = last_user(&edit.next)
            .attachments
            .iter()
            .map(|file| serde_json::to_value(&file.origin).unwrap())
            .collect();
        assert_eq!(origins, [desk, phone]);
    }

    #[test]
    fn a_wake_steered_into_is_not_editable() {
        let sent = |id: &str, turn: &str, wake: bool| {
            Block::User(UserBlock {
                id: id.into(),
                text: id.into(),
                started_at: (id != "steer").then_some(1_000),
                provider_turn_id: Some(turn.into()),
                wake: wake.then_some(minicode_protocol::sessions::Wake {
                    reason: minicode_protocol::sessions::WakeReason::Background,
                    summary: None,
                }),
                ..UserBlock::default()
            })
        };
        let mut idle = value(
            "s1",
            vec![
                sent("first", "t1", false),
                assistant("a1", "Started"),
                sent("woke", "t2", true),
                assistant("a2", "Tests failed"),
                sent("steer", "t2", false),
                assistant("a3", "Fixed"),
            ],
        );
        idle.session.harness = codex::ID;
        idle.session.model = "codex:gpt-5".into();
        let mut core = state(vec![SessionState::saved(idle)]);
        core.harnesses.insert(
            codex::ID,
            descriptor(
                codex::ID,
                minicode_harness::api::Capabilities {
                    rewind_by_turn_id: true,
                    ..every_capability()
                },
            ),
        );
        assert_eq!(
            refused(admit_json(
                &core,
                SessionsEditLastTurn::NAME,
                "e",
                json!({ "sessionId": "s1", "text": "Instead" }),
                2_000
            )),
            (ErrorCode::Conflict, Some("wake_not_editable".to_owned()))
        );
    }

    #[test]
    fn keeps_only_the_running_turns_timed_question_open() {
        let (mut busy, run) = running("s1");
        busy.value.session.pending_question = Some(PendingQuestion {
            request_id: RequestId("7".into()),
            title: None,
            questions: Vec::new(),
            auto_resolve_at: Some(5_000),
        });
        let core = state(vec![busy.clone()]);
        let keep = |core: &CoreState, run: &str, request: &str| {
            admit_json(
                core,
                SessionsKeepQuestionOpen::NAME,
                "keep",
                json!({ "sessionId": "s1", "runId": run, "requestId": request }),
                2_000,
            )
        };
        let kept = keep(&core, &run, "7").unwrap();
        assert_eq!(
            kept.effects,
            vec![
                Effect::Publish,
                Effect::KeepQuestionOpen {
                    request: RequestId("7".into())
                }
            ]
        );
        assert!(kept.next.session.pending_question.is_some());
        assert_eq!(
            refused(keep(&core, "old-turn", "7")),
            (ErrorCode::Conflict, Some("stale_run".to_owned()))
        );
        assert_eq!(
            refused(keep(&core, &run, "8")),
            (ErrorCode::Conflict, Some("already_resolved".to_owned()))
        );
        if let Some(question) = busy.value.session.pending_question.as_mut() {
            question.auto_resolve_at = None;
        }
        assert_eq!(
            refused(keep(&state(vec![busy]), &run, "7")),
            (ErrorCode::Unsupported, Some("no_timed_question".to_owned()))
        );
    }

    #[test]
    fn a_card_only_turn_wraps_the_prompt_and_keeps_the_transcript_raw() {
        let note = NoteComposerCard {
            id: "note".into(),
            slug: "design".into(),
            title: "Design".into(),
            source_cwd: None,
            body: "Saved note body".into(),
        };
        let idle = value("s1", vec![user_block("u1", "Earlier")]);
        let core = state(vec![SessionState::saved(idle)]);
        let sent = admit_json(
            &core,
            SessionsSend::NAME,
            "note-only",
            json!({ "sessionId": "s1", "text": "", "presentation": { "noteCard": note } }),
            2_000,
        )
        .unwrap();
        assert!(submitted(&sent).text.contains("Saved note body"));
        let user = last_user(&sent.next);
        assert_eq!(user.text, "");
        assert_eq!(
            user.note_card,
            Some(NoteCard {
                id: "note".into(),
                slug: "design".into(),
                title: "Design".into(),
                source_cwd: None,
            })
        );
    }

    #[test]
    fn a_native_command_goes_as_typed_without_its_note() {
        let note = NoteComposerCard {
            id: "note".into(),
            slug: "design".into(),
            title: "Design".into(),
            source_cwd: None,
            body: "Do not expand".into(),
        };
        let idle = value("s1", Vec::new());
        let mut core = state(vec![SessionState::saved(idle)]);
        core.harnesses.insert(
            claude::ID,
            descriptor(
                claude::ID,
                minicode_harness::api::Capabilities {
                    raw_slash_commands: true,
                    ..every_capability()
                },
            ),
        );
        let sent = admit_json(
            &core,
            SessionsSend::NAME,
            "native",
            json!({ "sessionId": "s1", "text": "/custom @note/design",
                "presentation": { "noteCard": note } }),
            2_000,
        )
        .unwrap();
        assert_eq!(submitted(&sent).text, "/custom @note/design");
        assert_eq!(last_user(&sent.next).note_card, None);
    }

    #[test]
    fn sending_a_draft_takes_its_attachments_and_removes_it() {
        let file = minicode_protocol::sessions::Attachment {
            blob_id: None,
            path: Some("/repo/notes.txt".into()),
            name: "notes.txt".into(),
            mime_type: "text/plain".into(),
            kind: minicode_protocol::sessions::AttachmentKind::File,
            size: 5,
            origin: None,
        };
        let draft = Block::User(UserBlock {
            id: "draft-1".into(),
            text: "Plan this".into(),
            attachments: vec![file.clone()],
            draft: true,
            ..UserBlock::default()
        });
        let core = state(vec![SessionState::saved(value("s1", vec![draft]))]);
        let sent = admit_json(
            &core,
            SessionsSend::NAME,
            "send-draft",
            json!({ "sessionId": "s1", "text": "Plan this", "draftBlockId": "draft-1" }),
            2_000,
        )
        .unwrap();
        let ids: Vec<&str> = sent.next.session.blocks.iter().map(|b| b.id()).collect();
        assert_eq!(ids, ["send-draft"]);
        assert_eq!(last_user(&sent.next).attachments, vec![file]);
        let input = submitted(&sent);
        assert_eq!(input.attachments.len(), 1);
        let missing = admit_json(
            &core,
            SessionsSend::NAME,
            "m",
            json!({ "sessionId": "s1", "text": "x", "draftBlockId": "nope" }),
            2_000,
        );
        assert_eq!(refused(missing).0, ErrorCode::NotFound);
    }
}
