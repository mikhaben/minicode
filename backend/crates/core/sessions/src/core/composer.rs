use std::sync::Arc;

use crate::decide::{fields_changed, is_draft};
use crate::effects::Effect;
use crate::errors::{BlockKind, SessionError};
use minicode_protocol::sessions::{
    Block, HostSession, SessionDraftParams, SessionRemoveDraftParams, SessionStatus,
    SessionUsageLimitUpdateParams, UserBlock,
};
use minicode_transcript::apply::ChangedBlocks;
use minicode_transcript::session::title_from_prompt;

pub(crate) fn draft(
    next: &mut HostSession,
    params: &SessionDraftParams,
    command_id: &str,
) -> Result<(ChangedBlocks, Vec<Effect>), SessionError> {
    if next.status == SessionStatus::Running {
        return Err(SessionError::AlreadyRunning);
    }
    let blocks = &next.session.blocks;
    if blocks.iter().any(|block| is_draft(block)) {
        return Err(SessionError::DraftExists);
    }
    if blocks.iter().any(|block| block.id() == command_id) {
        return Err(SessionError::BlockIdInUse(command_id.to_owned()));
    }
    if blocks.is_empty() {
        next.session.title =
            title_from_prompt(&params.text, next.session.harness, &params.attachments);
    }
    next.session.blocks.push(Arc::new(Block::User(UserBlock {
        id: command_id.to_owned(),
        text: params.text.clone(),
        attachments: params.attachments.clone(),
        draft: true,
        ..UserBlock::default()
    })));
    let changed = ChangedBlocks {
        ids: vec![command_id.to_owned()],
        fields: true,
    };
    Ok((changed, Vec::new()))
}

pub(crate) fn remove_draft(
    next: &mut HostSession,
    params: &SessionRemoveDraftParams,
) -> Result<(ChangedBlocks, Vec<Effect>), SessionError> {
    let blocks = &mut next.session.blocks;
    let index = blocks
        .iter()
        .position(|block| is_draft(block) && block.id() == params.draft_block_id)
        .ok_or_else(|| SessionError::BlockNotFound {
            what: BlockKind::Draft,
            id: params.draft_block_id.clone(),
        })?;
    blocks.remove(index);
    Ok((fields_changed(), vec![Effect::Drain]))
}

pub(crate) fn usage_limit(
    next: &mut HostSession,
    params: &SessionUsageLimitUpdateParams,
) -> Result<(ChangedBlocks, Vec<Effect>), SessionError> {
    let limit = &mut next.session.usage_limit;
    if params.dismiss {
        *limit = None;
        return Ok((fields_changed(), vec![Effect::Drain]));
    }
    if let Some(limit) = limit {
        if let Some(resume) = params.resume_at_reset {
            limit.resume_at_reset = resume;
        }
        if limit.resets_at.is_none() {
            limit.resets_at = params.resets_at;
        }
    }
    Ok((fields_changed(), Vec::new()))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::core::fixtures::{
        admit_json, committed, refused, running, state, user_block, value,
    };
    use crate::decide::{AdmitOutcome, CoreState, SessionState};
    use minicode_kernel::error::ErrorCode;
    use minicode_protocol::Method;
    use minicode_protocol::sessions::UsageLimit;
    use minicode_protocol::sessions::{
        SessionsCompact, SessionsDraft, SessionsRemoveDraft, SessionsSend, SessionsUsageLimitUpdate,
    };

    fn drafts(value: &HostSession) -> Vec<&str> {
        value
            .session
            .blocks
            .iter()
            .filter(|block| is_draft(block))
            .map(|block| block.id())
            .collect()
    }

    fn draft_of(core: &CoreState, id: &str, text: &str) -> Result<AdmitOutcome, SessionError> {
        admit_json(
            core,
            SessionsDraft::NAME,
            id,
            json!({ "sessionId": "s1", "text": text }),
            2_000,
        )
    }

    #[test]
    fn one_draft_per_idle_session_titles_an_empty_one_and_removes_cleanly() {
        let core = state(vec![SessionState::saved(value("s1", Vec::new()))]);
        let drafted = draft_of(&core, "draft-2", "Later").unwrap();
        assert_eq!(drafted.effects, vec![Effect::Publish]);
        assert!(!drafted.checks_reservation);
        assert_eq!(drafts(&drafted.next), ["draft-2"]);
        assert_eq!(drafted.next.session.title, "claude · Later");
        assert_eq!(drafted.next.status, SessionStatus::Idle);

        let with_draft = state(vec![committed(&drafted)]);
        assert_eq!(
            refused(draft_of(&with_draft, "draft-3", "Again")),
            (ErrorCode::Conflict, Some("draft_exists".to_owned()))
        );
        let (busy, _) = running("s1");
        assert_eq!(
            refused(draft_of(&state(vec![busy]), "d", "Mid-turn")),
            (ErrorCode::Busy, Some("session_running".to_owned()))
        );

        let removed = admit_json(
            &with_draft,
            SessionsRemoveDraft::NAME,
            "remove-2",
            json!({ "sessionId": "s1", "draftBlockId": "draft-2" }),
            3_000,
        )
        .unwrap();
        assert!(removed.next.session.blocks.is_empty());
        assert_eq!(removed.next.session.title, "claude · Later");
        let missing = admit_json(
            &with_draft,
            SessionsRemoveDraft::NAME,
            "remove-x",
            json!({ "sessionId": "s1", "draftBlockId": "nope" }),
            3_000,
        );
        assert_eq!(refused(missing).0, ErrorCode::NotFound);
    }

    #[test]
    fn a_send_or_a_compaction_clears_the_old_draft() {
        let core = state(vec![SessionState::saved(value(
            "s1",
            vec![user_block("u0", "Earlier")],
        ))]);
        let with_draft = state(vec![committed(&draft_of(&core, "draft", "Later").unwrap())]);
        for (method, params) in [
            (
                SessionsSend::NAME,
                json!({ "sessionId": "s1", "text": "New work" }),
            ),
            (SessionsCompact::NAME, json!({ "sessionId": "s1" })),
        ] {
            let started = admit_json(&with_draft, method, "next", params, 3_000).unwrap();
            assert!(drafts(&started.next).is_empty(), "{method}");
            assert_eq!(started.next.status, SessionStatus::Running, "{method}");
        }
    }

    #[test]
    fn usage_limit_updates_keep_the_harness_reset_time() {
        let mut limited = value("s1", Vec::new());
        limited.session.usage_limit = Some(UsageLimit::default());
        let core = state(vec![SessionState::saved(limited)]);
        let update = |core: &CoreState, id: &str, params: serde_json::Value| {
            let mut params = params;
            params["sessionId"] = json!("s1");
            admit_json(core, SessionsUsageLimitUpdate::NAME, id, params, 2_000)
        };
        let reset = update(&core, "reset", json!({ "resetsAt": 1_900_000_000_000_i64 })).unwrap();
        let auto = update(
            &state(vec![committed(&reset)]),
            "auto",
            json!({ "resumeAtReset": true }),
        )
        .unwrap();
        assert_eq!(
            auto.next.session.usage_limit,
            Some(UsageLimit {
                resets_at: Some(1_900_000_000_000),
                resume_at_reset: true,
                rotation_error: None,
                account_block: None
            })
        );
        let later = update(
            &state(vec![committed(&auto)]),
            "later",
            json!({ "resetsAt": 2_000_000_000_000_i64 }),
        )
        .unwrap();
        assert_eq!(
            later
                .next
                .session
                .usage_limit
                .and_then(|limit| limit.resets_at),
            Some(1_900_000_000_000)
        );
        let dismissed = update(
            &state(vec![committed(&auto)]),
            "dismiss",
            json!({ "dismiss": true }),
        )
        .unwrap();
        assert_eq!(dismissed.next.session.usage_limit, None);
        let free = state(vec![SessionState::saved(value("s1", Vec::new()))]);
        let nothing = update(&free, "n", json!({ "resumeAtReset": true })).unwrap();
        assert_eq!(nothing.next.session.usage_limit, None);
        assert_eq!(
            refused(update(&core, "none", json!({}))).0,
            ErrorCode::BadRequest
        );
    }
}
