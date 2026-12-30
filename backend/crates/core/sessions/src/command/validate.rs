use super::*;

pub(super) fn validate(command: &ParsedCommand) -> Result<(), SessionError> {
    match command {
        ParsedCommand::Create(create) => {
            let create = &create.params;
            id(&create.project_id, "project id", "project_id_chars")?;
            if let Some(cwd) = &create.worktree_cwd {
                worktree_cwd(cwd)?;
            }
            if let Some(branch) = &create.auto_worktree_branch {
                auto_branch(branch, create.worktree_cwd.is_some())?;
            }
            text(&create.model, "model", "model_chars", MODEL_CHARS)?;
            model_settings(&create.model_settings)?;
            super::super::fallback::check_models(&create.fallback_models)?;
            if create.runtime_mode == RuntimeMode::Unknown {
                return Err(invalid("the runtime mode is not one this daemon knows"));
            }
            if create.agent_mode == Some(AgentModeSetting::Unknown) {
                return Err(invalid("the agent mode is not one this daemon knows"));
            }
            if let Some(presentation) = &create.presentation
                && let Some(title) = &presentation.title
            {
                text(title, "title", "session_title_chars", SESSION_TITLE_CHARS)?;
            }
            if let Some(SessionMessage {
                text,
                attachments,
                presentation,
                ..
            }) = &create.initial_message
            {
                let carded = presentation.as_ref().is_some_and(carries_card);
                message(text, attachments, carded)?;
            }
            undo_window(command.undo_ms())?;
        }
        ParsedCommand::Send(send) => {
            id(&send.session_id, "session id", "session_id_chars")?;
            let carried = send.draft_block_id.is_some()
                || send.presentation.as_ref().is_some_and(carries_card);
            message(&send.text, &send.attachments, carried)?;
            follow_up(send.follow_up)?;
            if let Some(draft) = &send.draft_block_id {
                id(draft, "draft block id", "block_id_chars")?;
            }
            undo_window(send.undo_ms)?;
        }
        ParsedCommand::Configure(configure) => {
            id(&configure.session_id, "session id", "session_id_chars")?;
            text(&configure.model, "model", "model_chars", MODEL_CHARS)?;
            model_settings(&configure.model_settings)?;
            if configure.runtime_mode == RuntimeMode::Unknown {
                return Err(invalid("the runtime mode is not one this daemon knows"));
            }
        }
        ParsedCommand::Draft(draft) => {
            id(&draft.session_id, "session id", "session_id_chars")?;
            message(&draft.text, &draft.attachments, false)?;
        }
        ParsedCommand::RemoveDraft(remove) => {
            id(&remove.session_id, "session id", "session_id_chars")?;
            id(&remove.draft_block_id, "draft block id", "block_id_chars")?;
        }
        ParsedCommand::Compact(compact) => {
            id(&compact.session_id, "session id", "session_id_chars")?;
        }
        ParsedCommand::EditLastTurn(edit) => {
            id(&edit.session_id, "session id", "session_id_chars")?;
            let carded = edit.presentation.as_ref().is_some_and(carries_card);
            message(&edit.text, &edit.attachments, carded)?;
            undo_window(edit.undo_ms)?;
        }
        ParsedCommand::KeepQuestionOpen(keep) => {
            id(&keep.session_id, "session id", "session_id_chars")?;
            id(&keep.run_id, "run id", "run_id_chars")?;
            harness_request_id(&keep.request_id.0)?;
        }
        ParsedCommand::UsageLimitUpdate(update) => {
            id(&update.session_id, "session id", "session_id_chars")?;
            if !update.dismiss && update.resume_at_reset.is_none() && update.resets_at.is_none() {
                return Err(invalid(
                    "a usage limit update dismisses it or sets resumeAtReset or resetsAt",
                ));
            }
        }
        ParsedCommand::Cancel(cancel) => {
            id(&cancel.session_id, "session id", "session_id_chars")?;
            if let Some(run_id) = &cancel.run_id {
                id(run_id, "run id", "run_id_chars")?;
            }
        }
        ParsedCommand::Queue(queue) => {
            id(&queue.session_id, "session id", "session_id_chars")?;
            let carded = queue.presentation.as_ref().is_some_and(carries_card);
            message(&queue.text, &queue.attachments, carded)?;
            follow_up(queue.follow_up)?;
            undo_window(queue.undo_ms)?;
        }
        ParsedCommand::Steer(steer) => {
            id(&steer.session_id, "session id", "session_id_chars")?;
            let carded = steer.presentation.as_ref().is_some_and(carries_card);
            message(&steer.text, &steer.attachments, carded)?;
            undo_window(steer.undo_ms)?;
        }
        ParsedCommand::Reset(reset) => {
            id(&reset.params.session_id, "session id", "session_id_chars")?;
        }
        ParsedCommand::Fork(fork) => {
            id(&fork.params.session_id, "session id", "session_id_chars")?;
        }
        ParsedCommand::UndoSend(undo) => {
            id(&undo.session_id, "session id", "session_id_chars")?;
            id(&undo.message_id, "sending message id", "message_id_chars")?;
        }
        ParsedCommand::QueueUpdate(update) => {
            id(&update.session_id, "session id", "session_id_chars")?;
            id(&update.queue_id, "queued message id", "queue_id_chars")?;
            prompt(&update.text)?;
            if let Some(attachments) = &update.attachments {
                attachment_list(attachments)?;
            }
            update.expected.as_ref().map_or(Ok(()), baseline)?;
        }
        ParsedCommand::QueueMove(params) => {
            id(&params.session_id, "session id", "session_id_chars")?;
            id(&params.queue_id, "queued message id", "queue_id_chars")?;
            if let Some(before) = &params.before_queue_id {
                id(before, "queued message id", "queue_id_chars")?;
            }
        }
        ParsedCommand::QueueRemove(remove) => {
            id(&remove.session_id, "session id", "session_id_chars")?;
            id(&remove.queue_id, "queued message id", "queue_id_chars")?;
            remove.expected.as_ref().map_or(Ok(()), baseline)?;
        }
        ParsedCommand::QueueHold(entry)
        | ParsedCommand::QueueRelease(entry)
        | ParsedCommand::QueueSteer(entry)
        | ParsedCommand::QueueForceSteer(entry) => {
            id(&entry.session_id, "session id", "session_id_chars")?;
            id(&entry.queue_id, "queued message id", "queue_id_chars")?;
        }
        ParsedCommand::QueueResume(resume) => {
            id(&resume.session_id, "session id", "session_id_chars")?;
        }
        ParsedCommand::Approve(approve) => {
            id(&approve.session_id, "session id", "session_id_chars")?;
            id(&approve.run_id, "run id", "run_id_chars")?;
            harness_request_id(&approve.request_id.0)?;
            if !matches!(
                approve.decision,
                ApprovalDecision::Allow | ApprovalDecision::Deny
            ) {
                return Err(invalid("a decision is allow or deny"));
            }
        }
        ParsedCommand::Answer(answer) => {
            id(&answer.session_id, "session id", "session_id_chars")?;
            id(&answer.run_id, "run id", "run_id_chars")?;
            harness_request_id(&answer.request_id.0)?;
            reply(&answer.reply)?;
        }
        ParsedCommand::SelectWorktree(select) => {
            let params = &select.params;
            id(&params.session_id, "session id", "session_id_chars")?;
            if params.worktree_path.is_some() == params.mode.is_some() {
                return Err(refused(
                    "select_worktree_invalid",
                    "Select a worktree path or workspace mode",
                ));
            }
            if params.mode == Some(WorkspaceMode::Unknown) {
                return Err(invalid("the workspace mode is not one this daemon knows"));
            }
            for (path, label, limit) in [
                (
                    &params.worktree_path,
                    "worktree path",
                    "worktree_path_chars",
                ),
                (&params.base, "worktree base", "worktree_base_chars"),
            ] {
                if let Some(path) = path {
                    text(path, label, limit, WORKTREE_CWD_CHARS)?;
                }
            }
            if let Some(branch) = &params.auto_worktree_branch {
                auto_branch(branch, params.worktree_path.is_some())?;
            }
        }
        ParsedCommand::SetAgentMode(set) => {
            id(&set.session_id, "session id", "session_id_chars")?;
            if set.mode == AgentModeSetting::Unknown {
                return Err(invalid("the agent mode is not one this daemon knows"));
            }
        }
        ParsedCommand::AddObjective(add) => {
            id(&add.session_id, "session id", "session_id_chars")?;
        }
        ParsedCommand::UpdateObjective(update) => {
            id(&update.session_id, "session id", "session_id_chars")?;
        }
        ParsedCommand::RemoveObjective(remove) => {
            id(&remove.session_id, "session id", "session_id_chars")?;
        }
        ParsedCommand::NativeStop(stop) => {
            id(&stop.session_id, "session id", "session_id_chars")?;
            id(&stop.agent_id, "native agent id", "native_agent_id_chars")?;
            id(
                &stop.execution_id,
                "native execution id",
                "native_execution_id_chars",
            )?;
        }
        ParsedCommand::NativeMessage(message) => {
            id(&message.session_id, "session id", "session_id_chars")?;
            id(
                &message.agent_id,
                "native agent id",
                "native_agent_id_chars",
            )?;
            id(
                &message.execution_id,
                "native execution id",
                "native_execution_id_chars",
            )?;
            if message.intent == NativeMessageIntent::Unknown {
                return Err(invalid("a native message's intent is steer or start"));
            }
            if message.text.trim().is_empty() {
                return Err(SessionError::EmptyMessage);
            }
            prompt(&message.text)?;
        }
        ParsedCommand::NativeApprove(approve) => {
            id(&approve.session_id, "session id", "session_id_chars")?;
            id(
                &approve.agent_id,
                "native agent id",
                "native_agent_id_chars",
            )?;
            id(
                &approve.execution_id,
                "native execution id",
                "native_execution_id_chars",
            )?;
            harness_request_id(&approve.request_id.0)?;
            if !matches!(
                approve.decision,
                ApprovalDecision::Allow | ApprovalDecision::Deny
            ) {
                return Err(invalid("a decision is allow or deny"));
            }
        }
        ParsedCommand::NativeAnswer(answer) => {
            id(&answer.session_id, "session id", "session_id_chars")?;
            id(&answer.agent_id, "native agent id", "native_agent_id_chars")?;
            id(
                &answer.execution_id,
                "native execution id",
                "native_execution_id_chars",
            )?;
            harness_request_id(&answer.request_id.0)?;
            reply(&answer.reply)?;
        }
    }
    Ok(())
}

pub(crate) fn normalize_objective(text: &str) -> Result<String, SessionError> {
    let text = minicode_display::objectives::normalize_objective(text);
    if text.is_empty() {
        return Err(SessionError::InvalidParams(
            "objective text is empty".to_owned(),
        ));
    }
    Ok(text)
}

pub(crate) fn validate_objectives<'a>(
    texts: impl Iterator<Item = &'a str>,
) -> Result<(), SessionError> {
    let texts: Vec<_> = texts.collect();
    let block = ObjectivesLimit {
        name: "objectives_block_chars",
        max: OBJECTIVES_BLOCK_CHARS,
        asked: minicode_transcript::agent_app::format_objectives(&texts)
            .map_or(0, |block| block.chars().count()),
    };
    let Some(ObjectivesLimit { name, max, asked }) =
        objectives_limit(&texts).or((block.asked > block.max).then_some(block))
    else {
        return Ok(());
    };
    let exceeded = LimitExceeded {
        name,
        limit: max as u64,
        actual: asked as u64,
    };
    let mut error = BackendError::new(ErrorCode::LimitExceeded, exceeded.to_string());
    error.limit = Some(Box::new(exceeded.into()));
    Err(SessionError::Wire(error))
}

fn auto_branch(branch: &str, with_worktree: bool) -> Result<(), SessionError> {
    if with_worktree && is_auto_worktree_branch(branch) {
        return Ok(());
    }
    Err(refused(
        "auto_worktree_branch_invalid",
        "An automatic branch is mc/ and eight lowercase letters or digits, with a worktree",
    ))
}

fn refused(reason: &'static str, message: &str) -> SessionError {
    SessionError::Wire(BackendError::new(ErrorCode::BadRequest, message).with_reason(reason))
}

pub(crate) fn validate_text_run(params: &TextRunParams) -> Result<(), SessionError> {
    let purpose = &params.purpose;
    let shaped = purpose.bytes().all(|byte| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-'
    });
    if purpose.is_empty() || !shaped {
        return Err(invalid("the purpose is characters of a-z, 0-9, _ and -"));
    }
    at_most(
        "The purpose is too long.",
        "purpose_chars",
        TEXT_RUN_PURPOSE_CHARS,
        chars(purpose),
    )?;
    if let Some(model) = &params.model {
        text(model, "model", "model_chars", MODEL_CHARS)?;
    }
    model_settings(&params.model_settings)?;
    text(
        &params.cwd,
        "folder",
        "text_run_cwd_chars",
        TEXT_RUN_CWD_CHARS,
    )?;
    if params.prompt.is_empty() || params.prompt.contains('\0') {
        return Err(invalid("the prompt is empty or holds NUL"));
    }
    prompt(&params.prompt)?;
    if let Some(thread) = &params.thread_id {
        text(thread, "thread", "thread_id_chars", TEXT_RUN_THREAD_CHARS)?;
    }
    Ok(())
}

fn message(text: &str, attachments: &[Attachment], carried: bool) -> Result<(), SessionError> {
    prompt(text)?;
    attachment_list(attachments)?;
    if text.trim().is_empty() && attachments.is_empty() && !carried {
        return Err(SessionError::EmptyMessage);
    }
    Ok(())
}

fn baseline(expected: &QueuedMessageBaseline) -> Result<(), SessionError> {
    prompt(&expected.text)?;
    attachment_list(&expected.attachments)
}

pub(crate) fn attachment_list(attachments: &[Attachment]) -> Result<(), SessionError> {
    at_most(
        "The message has too many attachments.",
        "attachments",
        ATTACHMENTS,
        attachments.len() as u64,
    )?;
    attachments.iter().try_for_each(attachment)
}

fn prompt(text: &str) -> Result<(), SessionError> {
    if text.contains('\0') {
        return Err(invalid("the prompt holds a NUL character"));
    }
    at_most(
        "The prompt is too long.",
        "prompt_chars",
        PROMPT_CHARS,
        chars(text),
    )
}

fn carries_card(presentation: &MessagePresentation) -> bool {
    presentation.note_card.is_some()
}

fn attachment(file: &Attachment) -> Result<(), SessionError> {
    text(
        &file.name,
        "attachment name",
        "attachment_name_chars",
        ATTACHMENT_NAME_CHARS,
    )?;
    text(
        &file.mime_type,
        "attachment type",
        "mime_type_chars",
        MIME_TYPE_CHARS,
    )?;
    if file.kind == AttachmentKind::Unknown {
        return Err(invalid("the attachment kind is not one this daemon knows"));
    }
    if file.mime_type == FOLDER_MIME && (file.path.is_none() || file.kind != AttachmentKind::File) {
        return Err(invalid("a folder attachment is a file by its path"));
    }
    match (&file.blob_id, &file.path) {
        (Some(blob), None) => id(blob, "blob id", "blob_id_chars"),
        (None, Some(path)) if !path.contains('\0') && Path::new(path).is_absolute() => Ok(()),
        (None, Some(_)) => Err(invalid("an attachment path is absolute, without NUL")),
        _ => Err(invalid(
            "an attachment names an uploaded blob or a local path, not both",
        )),
    }
}

fn follow_up(choice: Option<FollowUpBehavior>) -> Result<(), SessionError> {
    if choice == Some(FollowUpBehavior::Unknown) {
        return Err(invalid(
            "the follow-up behavior is not one this daemon knows",
        ));
    }
    Ok(())
}

fn model_settings(settings: &BTreeMap<String, String>) -> Result<(), SessionError> {
    at_most(
        "There are too many model settings.",
        "model_settings",
        MODEL_SETTINGS,
        settings.len() as u64,
    )?;
    for (key, value) in settings {
        let mut letters = key.chars();
        let valid_key = letters
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic())
            && letters.all(|rest| rest.is_ascii_alphanumeric())
            && key.len() <= MODEL_SETTING_KEY_CHARS;
        if !valid_key {
            return Err(invalid(&format!(
                "model setting {key:?} is not a letter followed by at most 63 letters or digits"
            )));
        }
        if value.contains('\0') {
            return Err(invalid(&format!(
                "model setting {key} holds a NUL character"
            )));
        }
        at_most(
            "A model setting is too long.",
            "model_setting_chars",
            MODEL_SETTING_CHARS,
            chars(value),
        )?;
    }
    Ok(())
}

pub(super) fn reply(reply: &QuestionReply) -> Result<(), SessionError> {
    let (answers, custom, files) = match reply {
        QuestionReply::Skipped => return Ok(()),
        QuestionReply::Answered {
            answers,
            custom,
            files,
        } => (answers, custom, files),
        QuestionReply::Unknown => {
            return Err(invalid("a reply is answered or skipped"));
        }
    };
    at_most(
        "The reply answers too many questions.",
        "answers",
        ANSWERS,
        answers.len() as u64,
    )?;
    at_most(
        "The reply answers too many questions.",
        "answers",
        ANSWERS,
        custom.len() as u64,
    )?;
    for (question, choices) in answers {
        at_most(
            "A question id is too long.",
            "answer_key_chars",
            HARNESS_ID_CHARS,
            chars(question),
        )?;
        at_most(
            "An answer has too many choices.",
            "answer_choices",
            ANSWER_CHOICES,
            choices.len() as u64,
        )?;
        for choice in choices {
            at_most(
                "An answer is too long.",
                "answer_option_id_chars",
                HARNESS_ID_CHARS,
                chars(choice),
            )?;
        }
    }
    for (question, written) in custom {
        at_most(
            "A question id is too long.",
            "answer_key_chars",
            HARNESS_ID_CHARS,
            chars(question),
        )?;
        at_most(
            "A written answer is too long.",
            "answer_chars",
            ANSWER_CHARS,
            chars(written),
        )?;
    }
    at_most(
        "The reply answers too many questions.",
        "answers",
        ANSWERS,
        files.len() as u64,
    )?;
    for (question, attached) in files {
        at_most(
            "A question id is too long.",
            "answer_key_chars",
            HARNESS_ID_CHARS,
            chars(question),
        )?;
        attachment_list(attached)?;
    }
    Ok(())
}

pub(crate) fn id(value: &str, label: &str, limit: &'static str) -> Result<(), SessionError> {
    text(value, label, limit, ID_CHARS)
}

fn harness_request_id(value: &str) -> Result<(), SessionError> {
    if value.trim().is_empty() {
        return Err(invalid("the request id is blank"));
    }
    at_most(
        "The request id is too long.",
        "request_id_chars",
        HARNESS_ID_CHARS,
        chars(value),
    )
}

fn undo_window(undo_ms: Option<u32>) -> Result<(), SessionError> {
    let Some(ms) = undo_ms else {
        return Ok(());
    };
    if ms == 0 {
        return Err(invalid("an Undo window is at least 1 ms"));
    }
    at_most(
        "The Undo window is too long.",
        "undo_ms",
        UNDO_MS,
        u64::from(ms),
    )
}

fn text(value: &str, label: &str, limit: &'static str, max: u64) -> Result<(), SessionError> {
    if value.trim().is_empty() || value.contains('\0') {
        return Err(invalid(&format!("the {label} is blank or holds NUL")));
    }
    at_most(
        &format!("The {label} is too long."),
        limit,
        max,
        chars(value),
    )
}

pub(crate) fn at_most(
    sentence: &str,
    name: &'static str,
    max: u64,
    actual: u64,
) -> Result<(), SessionError> {
    if actual <= max {
        return Ok(());
    }
    Err(SessionError::Limit {
        sentence: sentence.to_owned(),
        limit: LimitExceeded {
            name,
            limit: max,
            actual,
        },
    })
}

pub(crate) fn chars(text: &str) -> u64 {
    text.chars().count() as u64
}

fn worktree_cwd(cwd: &str) -> Result<(), SessionError> {
    if cwd.contains('\0') {
        return Err(SessionError::Wire(
            BackendError::new(ErrorCode::BadRequest, "Invalid working copy")
                .with_reason("worktree_cwd_invalid"),
        ));
    }
    at_most(
        "The working copy path is too long.",
        "worktree_cwd_chars",
        WORKTREE_CWD_CHARS,
        chars(cwd),
    )
}

pub(super) fn invalid(message: &str) -> SessionError {
    SessionError::InvalidCommand(message.to_owned())
}
