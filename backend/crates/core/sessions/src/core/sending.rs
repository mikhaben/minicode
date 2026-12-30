use std::time::Duration;

use minicode_kernel::error::BackendError;
use minicode_platform::store::Store;
use minicode_protocol::sessions::{
    CommandReceipt, HostSession, SendingMessage, SendingMethod, Session, SessionEditLastTurnParams,
    SessionQueueParams, SessionSendParams, SessionStatus, SessionSteerParams,
    SessionUndoSendParams,
};
use minicode_protocol::settings::FollowUpBehavior;
use minicode_transcript::apply::ChangedBlocks;

use crate::command::ParsedCommand;
use crate::decide::{
    AdmitOutcome, CommandContext, CoreState, Decision, admit, fields_changed, loaded, saves_quietly,
};
use crate::effects::Effect;
use crate::errors::{BlockKind, SessionError};

const RETRY: Duration = Duration::from_secs(1);
const RETRY_CAP: Duration = super::usage_resume::RECHECK;

pub(crate) fn retry_after(attempt: u32) -> Duration {
    RETRY.saturating_mul(1 << attempt.min(6)).min(RETRY_CAP)
}

pub(crate) fn passing(error: &SessionError) -> bool {
    super::queue::update_reserved(error)
        || matches!(
            error,
            SessionError::BranchSwitchInProgress | SessionError::Stopping | SessionError::Store(_)
        )
        || matches!(error, SessionError::Wire(error)
            if error.reason.as_deref() == Some("account_rotation_pending"))
}

pub(crate) fn hold(
    state: &CoreState,
    cmd: &ParsedCommand,
    ctx: &CommandContext,
    undo_ms: u32,
    now: i64,
) -> Result<AdmitOutcome, SessionError> {
    if !ctx.user_origin
        || ctx.grant.is_some()
        || ctx.wake.is_some()
        || !ctx.messages.is_empty()
        || ctx.creation.is_some()
    {
        return Err(SessionError::InvalidParams(
            "only a person's own message has an Undo window".to_owned(),
        ));
    }
    let plain = cmd.without_undo();
    let checked = admit(state, &plain, ctx, now)?;
    let setting = ctx.follow_up.unwrap_or_default();
    let message = held_message(&plain, &ctx.command_id.0, now + i64::from(undo_ms), setting)?;
    let (mut next, mut changed, checks_reservation) = match &plain {
        ParsedCommand::Create(create) => {
            let mut bare = create.clone();
            bare.params.initial_message = None;
            let created = admit(state, &ParsedCommand::Create(bare), ctx, now)?;
            (created.next, created.changed, true)
        }
        _ => {
            let id = plain.session_id().unwrap_or_default();
            let current = loaded(state, id)?;
            let mut next = current.value.clone();
            next.revision = current.saved.revision + 1;
            (next, current.pending.clone(), false)
        }
    };
    next.session.sending.push(message);
    keep_created_only_while_alone(&mut next.session);
    changed.merge(fields_changed());
    let receipt = CommandReceipt {
        command_id: ctx.command_id.0.clone(),
        session_id: next.session.id.clone(),
        revision: next.revision,
    };
    Ok(AdmitOutcome {
        next,
        changed,
        receipt,
        effects: vec![
            Effect::Publish,
            Effect::ArmSending {
                id: ctx.command_id.0.clone(),
                delay_ms: u64::from(undo_ms),
            },
        ],
        checks_reservation,
        uploads: checked.uploads,
        fork_source: None,
        facts: Vec::new(),
    })
}

fn held_message(
    cmd: &ParsedCommand,
    id: &str,
    until: i64,
    setting: FollowUpBehavior,
) -> Result<SendingMessage, SessionError> {
    let message =
        |method, text: &str, attachments: &[_], presentation: &Option<_>| SendingMessage {
            id: id.to_owned(),
            method,
            text: text.to_owned(),
            attachments: attachments.to_vec(),
            presentation: presentation.clone(),
            follow_up: None,
            created: false,
            draft_block_id: None,
            refresh_title: false,
            until,
            refused: None,
        };
    Ok(match cmd {
        ParsedCommand::Create(create) => {
            let Some(first) = &create.params.initial_message else {
                return Err(SessionError::InvalidParams(
                    "a create without a first message has nothing to hold".to_owned(),
                ));
            };
            SendingMessage {
                follow_up: Some(setting),
                created: true,
                ..message(
                    SendingMethod::Send,
                    &first.text,
                    &first.attachments,
                    &first.presentation,
                )
            }
        }
        ParsedCommand::Send(send) => SendingMessage {
            follow_up: Some(send.follow_up.unwrap_or(setting)),
            draft_block_id: send.draft_block_id.clone(),
            refresh_title: send.refresh_title,
            ..message(
                SendingMethod::Send,
                &send.text,
                &send.attachments,
                &send.presentation,
            )
        },
        ParsedCommand::Steer(steer) => SendingMessage {
            follow_up: Some(FollowUpBehavior::Steer),
            ..message(
                SendingMethod::Steer,
                &steer.text,
                &steer.attachments,
                &steer.presentation,
            )
        },
        ParsedCommand::Queue(queue) => SendingMessage {
            follow_up: Some(queue.follow_up.unwrap_or(setting)),
            ..message(
                SendingMethod::Queue,
                &queue.text,
                &queue.attachments,
                &queue.presentation,
            )
        },
        ParsedCommand::EditLastTurn(edit) => message(
            SendingMethod::EditLastTurn,
            &edit.text,
            &edit.attachments,
            &edit.presentation,
        ),
        other => {
            return Err(SessionError::InvalidParams(format!(
                "{} has no Undo window",
                other.method()
            )));
        }
    })
}

pub(crate) fn due_command(
    state: &CoreState,
    value: &HostSession,
    message: &SendingMessage,
) -> ParsedCommand {
    let session_id = value.session.id.clone();
    let (text, attachments, presentation) = (
        message.text.clone(),
        message.attachments.clone(),
        message.presentation.clone(),
    );
    let send = || {
        ParsedCommand::Send(Box::new(SessionSendParams {
            app: None,
            session_id: session_id.clone(),
            text: text.clone(),
            attachments: attachments.clone(),
            draft_block_id: message.draft_block_id.clone(),
            presentation: presentation.clone(),
            refresh_title: message.refresh_title,
            follow_up: message.follow_up,
            undo_ms: None,
        }))
    };
    if message.method == SendingMethod::EditLastTurn {
        return ParsedCommand::EditLastTurn(Box::new(SessionEditLastTurnParams {
            app: None,
            session_id,
            text,
            attachments,
            presentation,
            undo_ms: None,
        }));
    }
    if value.status != SessionStatus::Running || message.draft_block_id.is_some() {
        return send();
    }
    let harness = super::configure::turn_harness(&value.session).unwrap_or(value.session.harness);
    let can_steer = state
        .harnesses
        .get(&harness)
        .is_some_and(|harness| harness.capabilities.steer);
    if can_steer && message.follow_up.unwrap_or_default() == FollowUpBehavior::Steer {
        ParsedCommand::Steer(Box::new(SessionSteerParams {
            app: None,
            session_id,
            text,
            attachments,
            presentation,
            undo_ms: None,
        }))
    } else {
        ParsedCommand::Queue(Box::new(SessionQueueParams {
            app: None,
            session_id,
            text,
            attachments,
            presentation,
            follow_up: Some(FollowUpBehavior::Queue),
            undo_ms: None,
        }))
    }
}

impl super::SessionCore {
    pub(super) fn steer_or_new_turn(
        &self,
        command: ParsedCommand,
        ctx: &CommandContext,
    ) -> ParsedCommand {
        let ParsedCommand::Steer(steer) = command else {
            return command;
        };
        let idle = self
            .state
            .sessions
            .get(&steer.session_id)
            .is_some_and(|state| state.value.status != SessionStatus::Running);
        if !idle || !ctx.user_origin || ctx.grant.is_some() || ctx.queued_message_id.is_some() {
            return ParsedCommand::Steer(steer);
        }
        ParsedCommand::Send(Box::new(SessionSendParams {
            app: steer.app,
            session_id: steer.session_id,
            text: steer.text,
            attachments: steer.attachments,
            draft_block_id: None,
            presentation: steer.presentation,
            refresh_title: false,
            follow_up: Some(FollowUpBehavior::Steer),
            undo_ms: steer.undo_ms,
        }))
    }
}

pub(crate) fn undo(
    current: &HostSession,
    next: &mut HostSession,
    params: &SessionUndoSendParams,
) -> Result<(ChangedBlocks, Vec<Effect>), SessionError> {
    keep_created_only_while_alone(&mut next.session);
    let taken_back = next
        .session
        .sending
        .iter()
        .find(|message| message.id == params.message_id);
    let created = taken_back.map(|message| message.created);
    let kept_uploads = taken_back
        .into_iter()
        .flat_map(|message| &message.attachments)
        .filter_map(|attachment| attachment.blob_id.as_deref())
        .filter_map(|id| minicode_runtime::blobs::BlobId::parse(id).ok())
        .collect();
    next.session
        .sending
        .retain(|message| message.id != params.message_id);
    let Some(created) = created else {
        let session = &current.session;
        let went = session
            .blocks
            .iter()
            .any(|block| block.id() == params.message_id)
            || session
                .queued_messages
                .iter()
                .any(|message| message.id == params.message_id);
        return Err(if went {
            SessionError::AlreadySent
        } else {
            SessionError::BlockNotFound {
                what: BlockKind::SendingMessage,
                id: params.message_id.clone(),
            }
        });
    };
    next.updated_at = current.updated_at;
    let effects = if created {
        vec![Effect::DeleteSession { kept_uploads }]
    } else {
        Vec::new()
    };
    Ok((fields_changed(), effects))
}

pub(crate) fn keep_created_only_while_alone(session: &mut Session) {
    if session.blocks.is_empty() && session.queued_messages.is_empty() && session.sending.len() == 1
    {
        return;
    }
    for message in &mut session.sending {
        message.created = false;
    }
}

pub(crate) fn refused(
    state: &CoreState,
    session_id: &str,
    id: &str,
    error: BackendError,
) -> Decision {
    let Some(current) = state.sessions.get(session_id) else {
        return Decision::default();
    };
    let mut next = current.clone();
    let Some(message) = next
        .value
        .session
        .sending
        .iter_mut()
        .find(|message| message.id == id)
    else {
        return Decision::default();
    };
    message.refused = Some(error);
    next.pending.fields = true;
    Decision {
        next: Some(next),
        ..saves_quietly()
    }
}

pub(crate) async fn armed_at_boot(
    store: &Store,
) -> Result<Vec<(String, String, i64)>, SessionError> {
    let rows: Vec<(String, String)> = store
        .read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, json_extract(body, '$.session.sending') FROM sessions \
                 WHERE CASE WHEN json_valid(body) \
                 THEN json_array_length(body, '$.session.sending') END > 0 \
                 ORDER BY id",
            )?;
            let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
        .await?;
    let mut armed = Vec::new();
    for (session_id, sending) in rows {
        let messages: Vec<SendingMessage> =
            serde_json::from_str(&sending).map_err(|source| SessionError::Encode {
                what: format!("the messages session {session_id} holds in their Undo window"),
                source,
            })?;
        armed.extend(
            messages
                .into_iter()
                .filter(|message| message.refused.is_none())
                .map(|message| (session_id.clone(), message.id, message.until)),
        );
    }
    Ok(armed)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::core::fixtures::{
        PROJECT, admit_json, committed, ctx, refused as refusal, running, state, user_block, value,
    };
    use crate::decide::SessionState;
    use minicode_kernel::error::ErrorCode;
    use minicode_protocol::Method;
    use minicode_protocol::sessions::{
        SessionsCreate, SessionsEditLastTurn, SessionsSend, SessionsSteer, SessionsUndoSend,
    };

    fn idle() -> CoreState {
        state(vec![SessionState::saved(value("s1", Vec::new()))])
    }

    fn held_send(core: &CoreState, id: &str, now: i64) -> AdmitOutcome {
        admit_json(
            core,
            SessionsSend::NAME,
            id,
            json!({"sessionId":"s1","text":"Ship it","followUp":"queue","undoMs":2500}),
            now,
        )
        .expect("the hold")
    }

    fn due(core: &CoreState, id: &str, now: i64) -> Result<AdmitOutcome, SessionError> {
        let current = &core.sessions["s1"].value;
        let message = current
            .session
            .sending
            .iter()
            .find(|message| message.id == id)
            .expect("held");
        let command = due_command(core, current, message);
        let ctx = CommandContext {
            sending_id: Some(id.to_owned()),
            ..ctx(id, None)
        };
        admit(core, &command, &ctx, now)
    }

    fn undo(core: &CoreState, id: &str, message: &str) -> Result<AdmitOutcome, SessionError> {
        admit_json(
            core,
            SessionsUndoSend::NAME,
            id,
            json!({"sessionId":"s1","messageId":message}),
            9_000,
        )
    }

    #[test]
    fn a_held_send_waits_without_a_turn() {
        let held = held_send(&idle(), "m1", 5_000);
        let next = &held.next;
        assert_eq!(next.status, SessionStatus::Idle);
        assert!(next.run_id.is_none());
        assert!(next.session.blocks.is_empty());
        assert_eq!(next.updated_at, 100);
        assert_eq!(next.revision, 2);
        assert_eq!(held.receipt.revision, 2);
        let message = &next.session.sending[0];
        assert_eq!(
            (message.id.as_str(), message.text.as_str(), message.until),
            ("m1", "Ship it", 7_500)
        );
        assert_eq!(message.follow_up, Some(FollowUpBehavior::Queue));
        assert_eq!(
            held.effects,
            vec![
                Effect::Publish,
                Effect::ArmSending {
                    id: "m1".to_owned(),
                    delay_ms: 2_500
                }
            ]
        );
        assert!(!held.checks_reservation);
    }

    #[test]
    fn the_window_ends_in_one_save_as_the_turn() {
        let core = state(vec![committed(&held_send(&idle(), "m1", 5_000))]);
        let went = due(&core, "m1", 7_500).expect("the turn");
        assert_eq!(went.next.status, SessionStatus::Running);
        assert!(went.next.session.sending.is_empty());
        assert_eq!(went.next.session.blocks[0].id(), "m1");
        assert_eq!(went.next.revision, 3);
        assert!(
            went.effects
                .iter()
                .any(|effect| matches!(effect, Effect::StartRun { .. }))
        );
    }

    #[test]
    fn undo_takes_back_only_the_held_message() {
        let core = state(vec![committed(&held_send(&idle(), "m1", 5_000))]);
        let undone = undo(&core, "u1", "m1").expect("the undo");
        assert!(undone.next.session.sending.is_empty());
        assert_eq!(undone.next.updated_at, 100);
        assert_eq!(undone.next.status, SessionStatus::Idle);
        assert!(undone.next.session.blocks.is_empty());
        assert_eq!(undone.next.session.title, "claude");
        let again = state(vec![committed(&undone)]);
        assert_eq!(
            refusal(undo(&again, "u2", "m1")),
            (
                ErrorCode::NotFound,
                Some("sending_message_not_found".to_owned())
            )
        );
        let went = state(vec![committed(&due(&core, "m1", 7_500).unwrap())]);
        assert_eq!(
            refusal(undo(&went, "u3", "m1")),
            (ErrorCode::Conflict, Some("already_sent".to_owned()))
        );
    }

    #[test]
    fn a_held_first_message_makes_its_session_at_once() {
        let params = json!({
            "projectId": PROJECT,
            "harness": "claude",
            "model": "claude:sonnet-5",
            "runtimeMode": "supervised",
            "initialMessage": {"text": "Start here", "undoMs": 2500}
        });
        let held = admit_json(&idle(), SessionsCreate::NAME, "c1", params, 5_000).unwrap();
        assert_eq!(held.next.status, SessionStatus::Idle);
        assert!(held.next.session.blocks.is_empty());
        assert_eq!(held.next.session.sending[0].text, "Start here");
        assert_eq!(held.next.session.sending[0].method, SendingMethod::Send);
        assert!(held.next.session.sending[0].created);
        assert!(held.checks_reservation);
        assert_eq!(held.receipt.session_id, held.next.session.id);
        let id = held.receipt.session_id.clone();
        let core = state(vec![committed(&held)]);
        let undone = admit_json(
            &core,
            SessionsUndoSend::NAME,
            "u1",
            json!({"sessionId": id, "messageId": "c1"}),
            6_000,
        )
        .unwrap();
        assert!(
            undone
                .effects
                .iter()
                .any(|effect| matches!(effect, Effect::DeleteSession { .. }))
        );
    }

    #[test]
    fn a_refused_first_message_leaves_the_turns_after_it() {
        let params = json!({
            "projectId": PROJECT,
            "harness": "claude",
            "model": "claude:sonnet-5",
            "runtimeMode": "supervised",
            "initialMessage": {"text": "Start here", "undoMs": 2500}
        });
        let held = admit_json(&idle(), SessionsCreate::NAME, "c1", params, 5_000).unwrap();
        let id = held.receipt.session_id.clone();
        let error = BackendError::new(ErrorCode::Unavailable, "harness gone");
        let refused = refused(&state(vec![committed(&held)]), &id, "c1", error)
            .next
            .expect("saved");
        let later = admit_json(
            &state(vec![refused]),
            SessionsSend::NAME,
            "m2",
            json!({"sessionId": id, "text": "Try again"}),
            8_000,
        )
        .expect("the later turn");
        assert!(!later.next.session.sending[0].created);
        let undone = admit_json(
            &state(vec![committed(&later)]),
            SessionsUndoSend::NAME,
            "u1",
            json!({"sessionId": id, "messageId": "c1"}),
            9_000,
        )
        .expect("the removal");
        assert!(
            !undone
                .effects
                .iter()
                .any(|effect| matches!(effect, Effect::DeleteSession { .. }))
        );
        assert!(undone.next.session.sending.is_empty());
        assert_eq!(undone.next.session.blocks[0].id(), "m2");
    }

    #[test]
    fn taking_back_a_first_message_keeps_a_session_with_more_in_it() {
        let mut first = held_send(&idle(), "c1", 5_000).next;
        first.session.sending[0].created = true;
        first
            .session
            .blocks
            .push(user_block("m2", "Try again").into());
        let undone = undo(&state(vec![SessionState::saved(first)]), "u1", "c1").unwrap();
        assert!(
            !undone
                .effects
                .iter()
                .any(|effect| matches!(effect, Effect::DeleteSession { .. }))
        );
        assert_eq!(undone.next.session.blocks.len(), 1);
    }

    #[test]
    fn only_a_creates_first_message_takes_its_session_back_with_it() {
        let held = held_send(&idle(), "m1", 5_000);
        assert!(!held.next.session.sending[0].created);
        let core = state(vec![committed(&held)]);
        let undone = undo(&core, "u1", "m1").unwrap();
        assert!(
            !undone
                .effects
                .iter()
                .any(|effect| matches!(effect, Effect::DeleteSession { .. }))
        );
    }

    #[test]
    fn the_hold_keeps_the_machines_follow_up_choice() {
        let core = idle();
        for setting in [FollowUpBehavior::Steer, FollowUpBehavior::Queue] {
            let command = crate::command::parse_command(
                SessionsSend::NAME,
                json!({"sessionId":"s1","text":"Go","undoMs":2500}),
            )
            .unwrap();
            let ctx = CommandContext {
                follow_up: Some(setting),
                ..ctx("m1", None)
            };
            let held = admit(&core, &command, &ctx, 5_000).unwrap();
            assert_eq!(held.next.session.sending[0].follow_up, Some(setting));
        }
        let own = held_send(&core, "m2", 5_000);
        assert_eq!(
            own.next.session.sending[0].follow_up,
            Some(FollowUpBehavior::Queue)
        );
    }

    #[test]
    fn retries_double_up_to_a_minute() {
        assert_eq!(retry_after(0), Duration::from_secs(1));
        assert_eq!(retry_after(3), Duration::from_secs(8));
        assert_eq!(retry_after(6), Duration::from_secs(60));
        assert_eq!(retry_after(u32::MAX), Duration::from_secs(60));
    }

    #[test]
    fn a_held_message_is_checked_now() {
        let (busy, _) = running("s1");
        let core = state(vec![busy]);
        assert_eq!(
            refusal(admit_json(
                &core,
                SessionsSend::NAME,
                "m1",
                json!({"sessionId":"s1","text":"Now","undoMs":2500}),
                5_000,
            )),
            (ErrorCode::Busy, Some("session_running".to_owned()))
        );
        let agent = CommandContext {
            user_origin: false,
            ..ctx("m2", None)
        };
        let command = crate::command::parse_command(
            SessionsSend::NAME,
            json!({"sessionId":"s1","text":"Now","undoMs":2500}),
        )
        .unwrap();
        assert_eq!(
            refusal(admit(&idle(), &command, &agent, 5_000)),
            (ErrorCode::BadRequest, Some("invalid_params".to_owned()))
        );
    }

    #[test]
    fn the_window_is_bounded() {
        for (ms, code) in [
            (0, ErrorCode::BadRequest),
            (10_001, ErrorCode::LimitExceeded),
        ] {
            let parsed = crate::command::parse_command(
                SessionsSend::NAME,
                json!({"sessionId":"s1","text":"Now","undoMs":ms}),
            );
            let error = BackendError::from(parsed.expect_err("refused"));
            assert_eq!(error.code, code);
            if code == ErrorCode::LimitExceeded {
                assert!(
                    error.message.ends_with("undo_ms=10000, asked for 10001"),
                    "{}",
                    error.message
                );
            }
        }
        assert!(
            crate::command::parse_command(
                SessionsSend::NAME,
                json!({"sessionId":"s1","text":"Now","undoMs":10_000}),
            )
            .is_ok()
        );
    }

    #[test]
    fn a_held_steer_touches_nothing_of_the_running_turn() {
        let (busy, _) = running("s1");
        let blocks = busy.value.session.blocks.len();
        let core = state(vec![busy]);
        let held = admit_json(
            &core,
            SessionsSteer::NAME,
            "st1",
            json!({"sessionId":"s1","text":"Also this","undoMs":2500}),
            5_000,
        )
        .unwrap();
        assert_eq!(held.next.session.blocks.len(), blocks);
        assert!(held.next.session.queued_messages.is_empty());
        assert_eq!(held.next.session.sending[0].method, SendingMethod::Steer);
        assert!(
            !held
                .effects
                .iter()
                .any(|effect| matches!(effect, Effect::Steer(_) | Effect::SafeInput { .. }))
        );
    }

    #[test]
    fn the_window_ends_by_the_session_then() {
        let message = |method, follow_up| SendingMessage {
            id: "m1".to_owned(),
            method,
            text: "Go".to_owned(),
            attachments: Vec::new(),
            presentation: None,
            follow_up,
            created: false,
            draft_block_id: None,
            refresh_title: false,
            until: 0,
            refused: None,
        };
        let idle = value("s1", Vec::new());
        let (busy, _) = running("s1");
        let busy = busy.value;
        let core = state(Vec::new());
        let method = |value: &HostSession, message: &SendingMessage| {
            due_command(&core, value, message).method()
        };
        let steer = message(SendingMethod::Steer, Some(FollowUpBehavior::Steer));
        let queue = message(SendingMethod::Send, Some(FollowUpBehavior::Queue));
        assert_eq!(method(&idle, &steer), SessionsSend::NAME);
        assert_eq!(method(&busy, &steer), SessionsSteer::NAME);
        assert_eq!(method(&busy, &queue), "sessions.queue");
        let edit = message(SendingMethod::EditLastTurn, None);
        assert_eq!(method(&busy, &edit), SessionsEditLastTurn::NAME);
        let draft = SendingMessage {
            draft_block_id: Some("d1".to_owned()),
            ..queue
        };
        assert_eq!(method(&busy, &draft), SessionsSend::NAME);
    }

    #[test]
    fn a_held_queue_does_not_turn_into_a_steer_on_antigravity() {
        let (mut busy, _) = running("s1");
        let harness = minicode_protocol::HarnessId::new("antigravity");
        busy.value.session.harness = harness;
        if let minicode_protocol::sessions::Block::User(user) =
            std::sync::Arc::make_mut(&mut busy.value.session.blocks[0])
            && let Some(model) = user.turn_model.as_mut()
        {
            model.harness = harness;
        }
        let queued = SendingMessage {
            id: "m1".into(),
            method: SendingMethod::Queue,
            text: "Later".into(),
            attachments: Vec::new(),
            presentation: None,
            follow_up: Some(FollowUpBehavior::Steer),
            created: false,
            draft_block_id: None,
            refresh_title: false,
            until: 0,
            refused: None,
        };
        let mut core = state(Vec::new());
        let mut antigravity = core.harnesses.values().next().unwrap().clone();
        antigravity.id = busy.value.session.harness;
        antigravity.capabilities.steer = false;
        core.harnesses.insert(antigravity.id, antigravity);
        assert_eq!(
            due_command(&core, &busy.value, &queued).method(),
            "sessions.queue"
        );
    }

    #[test]
    fn a_refusal_stays_on_the_message() {
        let core = state(vec![committed(&held_send(&idle(), "m1", 5_000))]);
        let error = BackendError::new(ErrorCode::Unavailable, "harness gone");
        let decision = refused(&core, "s1", "m1", error.clone());
        let next = decision.next.expect("saved");
        assert_eq!(next.value.session.sending[0].refused, Some(error));
        assert_eq!(
            decision.effects,
            vec![Effect::PersistQuietly, Effect::Publish]
        );
        let cleared = undo(&state(vec![next]), "u1", "m1").unwrap();
        assert!(cleared.next.session.sending.is_empty());
    }

    #[test]
    fn a_used_id_is_refused_at_the_tap() {
        let core = state(vec![SessionState::saved(value(
            "s1",
            vec![user_block("m1", "Earlier")],
        ))]);
        assert_eq!(
            refusal(admit_json(
                &core,
                SessionsSend::NAME,
                "m1",
                json!({"sessionId":"s1","text":"Again","undoMs":2500}),
                5_000,
            )),
            (ErrorCode::Conflict, Some("block_id_in_use".to_owned()))
        );
    }

    #[test]
    fn only_what_ends_by_itself_keeps_a_message_waiting() {
        let wire = |reason: &'static str| {
            SessionError::Wire(BackendError::new(ErrorCode::Busy, "held").with_reason(reason))
        };
        assert!(passing(&SessionError::UpdateReserved));
        assert!(passing(&wire("update_reserved")));
        assert!(passing(&wire("account_rotation_pending")));
        assert!(passing(&SessionError::BranchSwitchInProgress));
        assert!(passing(&SessionError::Stopping));
        assert!(!passing(&wire("session_running")));
        assert!(!passing(&SessionError::AlreadySent));
    }
}
