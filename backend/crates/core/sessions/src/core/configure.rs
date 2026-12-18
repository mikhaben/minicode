use std::path::PathBuf;

use crate::decide::{
    CoreState, Decision, SessionState, check_model, fields_changed, on_signal, saves_now,
};
use crate::effects::Effect;
use crate::errors::SessionError;
use minicode_display::session_title::{format_session_title, session_display_title};
use minicode_harness::api::{HarnessSignal, OpenRequest};
use minicode_protocol::HarnessId;
use minicode_protocol::sessions::{
    Block, HandoffReason, HostSession, Session, SessionConfigureParams, SessionHandoff,
    SessionStatus, TurnModel,
};
use minicode_transcript::apply::ChangedBlocks;
use minicode_transcript::context_usage::drop_context_window;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AppliedConfig {
    pub account: Option<String>,
    pub grant: bool,
    pub user_hooks: bool,
    pub disable_builtin_subagents: bool,
    pub cwd: PathBuf,
}

impl AppliedConfig {
    pub fn of(request: &OpenRequest) -> AppliedConfig {
        AppliedConfig {
            account: request
                .account
                .as_ref()
                .map(|account| account.place_id.clone()),
            grant: request.grant.is_some(),
            user_hooks: request.user_hooks,
            disable_builtin_subagents: request.disable_builtin_subagents,
            cwd: request.cwd.clone(),
        }
    }
}

pub(crate) fn needs_reopen(applied: &AppliedConfig, next: &AppliedConfig) -> bool {
    applied != next
}

pub(crate) fn admit(
    state: &CoreState,
    current: &SessionState,
    next: &mut HostSession,
    params: &SessionConfigureParams,
) -> Result<(ChangedBlocks, Vec<Effect>), SessionError> {
    let session = &current.value.session;
    let running = current.value.status == SessionStatus::Running;
    let harness = params.harness.unwrap_or(session.harness);
    if !state.harnesses.contains_key(&harness) {
        return Err(SessionError::HarnessUnavailable(harness));
    }
    check_model(state, harness, &params.model)?;
    let switching = harness != session.harness;
    if switching && current.background_work() > 0 {
        return Err(SessionError::BackgroundWorkRunning(
            current.background_work(),
        ));
    }
    let mut effects = Vec::new();
    if switching && !running {
        effects.push(Effect::Forget);
    }
    apply_model(
        state,
        session,
        &mut next.session,
        harness,
        &params.model,
        &params.model_settings,
    );
    next.session.runtime_mode = params.runtime_mode;
    Ok((fields_changed(), effects))
}

pub(crate) fn apply_model(
    state: &CoreState,
    session: &Session,
    next: &mut Session,
    harness: HarnessId,
    model: &str,
    settings: &std::collections::BTreeMap<String, String>,
) {
    let switching = harness != session.harness;
    next.title = if !switching {
        session.title.clone()
    } else if session.blocks.is_empty() {
        harness.as_str().to_owned()
    } else {
        let product = state
            .harnesses
            .get(&session.harness)
            .map_or("", |previous| previous.display_name.as_str());
        format_session_title(
            harness,
            session_display_title(&session.title, session.harness, product),
        )
    };
    if model != session.model {
        next.context = drop_context_window(session.context.as_ref());
    }
    next.harness = harness;
    next.model = model.to_owned();
    next.model_settings = settings.clone();
    if switching {
        switch_conversation(session, next, harness);
    }
}

pub(crate) fn switch_conversation(session: &Session, next: &mut Session, harness: HarnessId) {
    match &session.handoff {
        Some(handoff) if handoff.from == harness && handoff.conversation.is_some() => {
            next.provider_session_id.clone_from(&handoff.conversation);
            next.provider_transcript.clone_from(&handoff.transcript);
            next.handoff = None;
            return;
        }
        Some(_) => {}
        None => {
            next.handoff = turn_model(session).map(|model| SessionHandoff {
                from: model.harness,
                model: model.id.clone(),
                conversation: session.provider_session_id.clone(),
                transcript: session.provider_transcript.clone(),
                reason: HandoffReason::Switch,
            });
        }
    }
    next.provider_session_id = None;
    next.provider_transcript = None;
}

pub(crate) fn turn_model(session: &Session) -> Option<&TurnModel> {
    session
        .blocks
        .iter()
        .rev()
        .find_map(|block| match &**block {
            Block::User(user) if !user.draft => user.turn_model.as_ref(),
            _ => None,
        })
}

pub(crate) fn turn_harness(session: &Session) -> Option<HarnessId> {
    turn_model(session).map(|model| model.harness)
}

pub(crate) fn on_process_signal(
    state: &mut CoreState,
    session_id: &str,
    run_id: &str,
    harness: HarnessId,
    signal: &HarnessSignal,
    now: i64,
) -> Decision {
    if let HarnessSignal::Bound {
        resume, transcript, ..
    } = signal
        && let Some(current) = state.sessions.get_mut(session_id)
        && current.value.session.harness != harness
    {
        let Some(handoff) = current
            .value
            .session
            .handoff
            .as_mut()
            .filter(|handoff| handoff.from == harness)
        else {
            return Decision::default();
        };
        let transcript = transcript.as_ref().map(|path| path.display().to_string());
        let same = handoff.conversation.as_ref() == Some(&resume.0);
        if same && (transcript.is_none() || handoff.transcript == transcript) {
            return Decision::default();
        }
        handoff.conversation = Some(resume.0.clone());
        handoff.transcript = transcript;
        current.pending.fields = true;
        return saves_now();
    }
    on_signal(state, session_id, run_id, signal, now)
}

#[cfg(test)]
mod tests {
    use minicode_integrations::{claude, codex, pi};
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use super::*;
    use crate::command::parse_command;
    use crate::core::fixtures::{
        PROJECT, admit_json, descriptor, every_capability, running, state, user_block, value,
    };
    use minicode_harness::api::ResumeRef;
    use minicode_kernel::error::{BackendError, ErrorCode};
    use minicode_protocol::Method;
    use minicode_protocol::sessions::{ContextUsage, RuntimeMode};
    use minicode_protocol::sessions::{SessionsConfigure, SessionsCreate};
    use serde_json::json;

    fn configure(
        state: &CoreState,
        id: &str,
        params: serde_json::Value,
    ) -> Result<(HostSession, Vec<Effect>), SessionError> {
        let outcome = admit_json(state, SessionsConfigure::NAME, id, params, 2_000)?;
        Ok((outcome.next, outcome.effects))
    }

    fn params(extra: serde_json::Value) -> serde_json::Value {
        let mut params = json!({ "sessionId": "s1", "model": "claude:sonnet-5",
            "runtimeMode": "supervised" });
        params
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        params
    }

    fn idle_with_turn() -> SessionState {
        let Block::User(mut sent) = user_block("u1", "Original") else {
            unreachable!()
        };
        sent.turn_model = Some(TurnModel {
            harness: claude::ID,
            id: "claude:opus".into(),
            name: "Opus".into(),
        });
        let mut session = value("s1", vec![Block::User(sent)]);
        session.session.provider_transcript = Some("/claude/projects/-repo/c.jsonl".into());
        session.session.title = "claude · Original".into();
        session.session.provider_session_id = Some("claude-conversation".into());
        session.session.context = Some(ContextUsage {
            used: 10,
            window: Some(200),
        });
        SessionState::saved(session)
    }

    fn two_harnesses(sessions: Vec<SessionState>) -> CoreState {
        let mut core = state(sessions);
        core.harnesses
            .insert(codex::ID, descriptor(codex::ID, every_capability()));
        core
    }

    #[test]
    fn model_and_mode_changes_persist_and_leave_a_running_turn_alone() {
        let (busy, _) = running("s1");
        let (next, effects) = configure(
            &state(vec![busy]),
            "c1",
            params(
                json!({ "model": "claude:opus", "modelSettings": { "effort": "high" },
                "runtimeMode": "full-access" }),
            ),
        )
        .unwrap();
        assert_eq!(next.session.model, "claude:opus");
        assert_eq!(
            next.session.model_settings,
            BTreeMap::from([("effort".to_owned(), "high".to_owned())])
        );
        assert_eq!(next.session.runtime_mode, RuntimeMode::FullAccess);
        assert_eq!(next.status, SessionStatus::Running);
        assert_eq!(effects, vec![Effect::Publish]);
    }

    #[test]
    fn switching_back_never_resumes_a_lost_conversation() {
        let mut session = idle_with_turn().value.session;
        session.harness = codex::ID;
        session.provider_session_id = Some("codex-conversation".into());
        let lost = SessionHandoff {
            from: claude::ID,
            model: "claude:opus".into(),
            conversation: None,
            transcript: Some("/claude/projects/-repo/lost.jsonl".into()),
            reason: HandoffReason::Fresh,
        };
        session.handoff = Some(lost.clone());
        let mut next = session.clone();
        switch_conversation(&session, &mut next, claude::ID);
        assert_eq!(next.handoff, Some(lost));
        assert_eq!(next.provider_session_id, None);
        assert_eq!(next.provider_transcript, None);
    }

    #[test]
    fn a_switch_drops_the_old_conversation_relabels_the_title_and_the_window() {
        let (next, effects) = configure(
            &two_harnesses(vec![idle_with_turn()]),
            "switch",
            params(json!({ "harness": "codex", "model": "codex:gpt-5" })),
        )
        .unwrap();
        assert_eq!(next.session.harness, codex::ID);
        assert_eq!(next.session.provider_session_id, None);
        assert_eq!(next.session.provider_transcript, None);
        assert_eq!(
            next.session.handoff,
            Some(SessionHandoff {
                from: claude::ID,
                model: "claude:opus".into(),
                conversation: Some("claude-conversation".into()),
                transcript: Some("/claude/projects/-repo/c.jsonl".into()),
                reason: HandoffReason::Switch,
            })
        );
        assert_eq!(next.session.title, "codex · Original");
        assert_eq!(
            next.session.context,
            Some(ContextUsage {
                used: 10,
                window: None
            })
        );
        assert_eq!(effects, vec![Effect::Publish, Effect::Forget]);
    }

    #[test]
    fn a_switch_on_an_empty_session_just_changes_harness_and_forgets() {
        let core = two_harnesses(vec![SessionState::saved(value("s1", Vec::new()))]);
        let (next, effects) = configure(
            &core,
            "switch",
            params(json!({ "harness": "codex", "model": "codex:gpt-5" })),
        )
        .unwrap();
        assert_eq!(next.session.title, "codex");
        assert_eq!(next.session.handoff, None);
        assert_eq!(effects, vec![Effect::Publish, Effect::Forget]);
    }

    #[test]
    fn a_second_switch_keeps_the_first_source_and_switching_back_resumes_it() {
        let mut core = two_harnesses(vec![idle_with_turn()]);
        core.harnesses
            .insert(pi::ID, descriptor(pi::ID, every_capability()));
        let step = |core: &mut CoreState, id: &str, harness: &str, model: &str| {
            let (next, _) = configure(
                core,
                id,
                params(json!({ "harness": harness, "model": model })),
            )
            .unwrap();
            core.sessions
                .insert("s1".into(), SessionState::saved(next.clone()));
            next.session
        };
        let first = step(&mut core, "to-codex", "codex", "codex:gpt-5");
        let second = step(&mut core, "to-pi", "pi", "pi:x");
        assert_eq!(second.handoff, first.handoff);
        assert_eq!(second.provider_session_id, None);
        let back = step(&mut core, "back", "claude", "claude:opus");
        assert_eq!(back.handoff, None);
        assert_eq!(
            back.provider_session_id.as_deref(),
            Some("claude-conversation")
        );
        assert_eq!(
            back.provider_transcript.as_deref(),
            Some("/claude/projects/-repo/c.jsonl")
        );
    }

    #[test]
    fn a_switch_during_a_turn_waits_for_it_and_follows_its_conversation() {
        let (mut busy, run) = running("s1");
        busy.value.session.provider_session_id = Some("c-old".into());
        let mut core = two_harnesses(vec![busy]);
        let (next, effects) = configure(
            &core,
            "switch",
            params(json!({ "harness": "codex", "model": "codex:gpt-5" })),
        )
        .unwrap();
        assert_eq!(effects, vec![Effect::Publish]);
        assert_eq!(next.status, SessionStatus::Running);
        let handoff = next.session.handoff.clone().unwrap();
        assert_eq!(
            (handoff.from, handoff.conversation.as_deref()),
            (claude::ID, Some("c-old"))
        );
        core.sessions.insert("s1".into(), {
            let mut state = SessionState::saved(next);
            state.run = core.sessions["s1"].run.clone();
            state
        });
        let bound = HarnessSignal::Bound {
            resume: ResumeRef("c-new".into()),
            model: None,
            transcript: Some(PathBuf::from("/claude/c-new.jsonl")),
        };
        let decision = on_process_signal(&mut core, "s1", &run, claude::ID, &bound, 3_000);
        assert!(decision.effects.contains(&Effect::Persist {
            event: crate::store::SaveEvent::Changed
        }));
        let session = &core.sessions["s1"].value.session;
        assert_eq!(session.provider_session_id, None);
        let handoff = session.handoff.as_ref().unwrap();
        assert_eq!(handoff.conversation.as_deref(), Some("c-new"));
        assert_eq!(handoff.transcript.as_deref(), Some("/claude/c-new.jsonl"));
        let again = HarnessSignal::Bound {
            resume: ResumeRef("c-new".into()),
            model: None,
            transcript: None,
        };
        let decision = on_process_signal(&mut core, "s1", &run, claude::ID, &again, 3_100);
        assert!(decision.effects.is_empty());
        assert_eq!(
            core.sessions["s1"]
                .value
                .session
                .handoff
                .as_ref()
                .unwrap()
                .transcript
                .as_deref(),
            Some("/claude/c-new.jsonl")
        );
    }

    #[test]
    fn an_unregistered_harness_is_unavailable() {
        let core = state(vec![idle_with_turn()]);
        let error = BackendError::from(
            configure(
                &core,
                "c",
                params(json!({ "harness": "pi", "model": "pi:x" })),
            )
            .expect_err("pi doesn't run here"),
        );
        assert_eq!(
            (error.code, error.reason.as_deref()),
            (ErrorCode::Unavailable, Some("harness_unavailable"))
        );
        let malformed = parse_command(
            SessionsConfigure::NAME,
            params(json!({ "harness": "Cursor!" })),
        );
        assert_eq!(
            BackendError::from(malformed.expect_err("Cursor!")).code,
            ErrorCode::BadRequest
        );
    }

    #[test]
    fn a_model_of_another_harness_or_none_is_refused() {
        let core = two_harnesses(vec![idle_with_turn()]);
        let refused = |result: Result<_, SessionError>| {
            let error = BackendError::from(result.expect_err("refused"));
            (error.code, error.reason)
        };
        let mismatch = (
            ErrorCode::BadRequest,
            Some("model_harness_mismatch".to_owned()),
        );
        let missing = (ErrorCode::BadRequest, Some("model_missing".to_owned()));
        assert_eq!(
            refused(configure(
                &core,
                "c1",
                params(json!({ "model": "codex:gpt-5" }))
            )),
            mismatch
        );
        assert_eq!(
            refused(configure(
                &core,
                "c2",
                params(json!({ "harness": "codex", "model": "claude:claude-haiku-4-5" }))
            )),
            mismatch
        );
        assert_eq!(
            refused(configure(
                &core,
                "c3",
                params(json!({ "model": "claude:" }))
            )),
            missing
        );
        let (kept, _) = configure(
            &core,
            "c4",
            params(json!({ "model": "claude:nonexistent-model-xyz" })),
        )
        .unwrap();
        assert_eq!(kept.session.model, "claude:nonexistent-model-xyz");

        let create = |id: &str, harness: &str, model: &str| {
            admit_json(
                &core,
                SessionsCreate::NAME,
                id,
                json!({ "projectId": PROJECT, "harness": harness, "model": model,
                    "runtimeMode": "supervised" }),
                2_000,
            )
            .map(|outcome| (outcome.next, outcome.effects))
        };
        assert_eq!(
            refused(create("n1", "codex", "claude:claude-haiku-4-5")),
            mismatch
        );
        assert_eq!(refused(create("n2", "codex", "codex:")), missing);
        let (created, _) = create("n3", "codex", "codex:gpt-nonexistent-luna").unwrap();
        assert_eq!(created.session.model, "codex:gpt-nonexistent-luna");
    }

    #[test]
    fn a_switch_over_running_background_work_is_refused() {
        for native in [false, true] {
            let mut waiting = idle_with_turn();
            if native {
                waiting.native_jobs = 2;
            } else {
                waiting.value.session.background_tasks =
                    vec!["npm test".into(), "npm run dev".into()];
            }
            let core = two_harnesses(vec![waiting]);
            let error = BackendError::from(
                configure(
                    &core,
                    "switch",
                    params(json!({ "harness": "codex", "model": "codex:gpt-5" })),
                )
                .expect_err("the switch would end the background work"),
            );
            assert_eq!(
                (error.code, error.reason.as_deref()),
                (ErrorCode::Busy, Some("background_work_running"))
            );
            assert_eq!(
                error.message,
                "2 background tasks are running; this change restarts the agent. Stop them or wait."
            );
            let (next, effects) =
                configure(&core, "model", params(json!({ "model": "claude:opus" })))
                    .expect("a model change waits for the next turn");
            assert_eq!(next.session.model, "claude:opus");
            assert_eq!(effects, vec![Effect::Publish]);
        }
    }

    #[test]
    fn a_process_reopens_only_when_a_launch_setting_differs() {
        let applied = AppliedConfig {
            account: None,
            grant: false,
            user_hooks: true,
            disable_builtin_subagents: false,
            cwd: PathBuf::from("/repo"),
        };
        assert!(!needs_reopen(&applied, &applied.clone()));
        for changed in [
            AppliedConfig {
                account: Some("work".into()),
                ..applied.clone()
            },
            AppliedConfig {
                grant: true,
                ..applied.clone()
            },
            AppliedConfig {
                user_hooks: false,
                ..applied.clone()
            },
            AppliedConfig {
                disable_builtin_subagents: true,
                ..applied.clone()
            },
            AppliedConfig {
                cwd: PathBuf::from("/repo/worktree"),
                ..applied.clone()
            },
        ] {
            assert!(needs_reopen(&applied, &changed), "{changed:?}");
        }
    }
}
