use super::*;

pub(crate) fn automation_triggers(definition: &AutomationUpsert) -> Vec<AutomationTrigger> {
    definition.triggers.clone()
}

pub(crate) fn validate_upsert(
    input: &AutomationUpsert,
    known: &KnownIds,
    forges: &minicode_forges::Forges,
) -> Result<(), BackendError> {
    let invalid = |message: &str| {
        BackendError::new(ErrorCode::BadRequest, message.to_owned())
            .with_reason("invalid_automation")
    };
    let id_ok = (1..=MAX_AUTOMATION_ID).contains(&input.id.len())
        && input
            .id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if !id_ok {
        return Err(invalid(
            "An automation id is 1 to 80 letters, digits, '-' or '_'.",
        ));
    }
    let bytes = |text: &str| text.len() as u64;
    limit(
        "max_automation_name",
        MAX_AUTOMATION_NAME,
        bytes(&input.name),
    )?;
    limit(
        "max_automation_prompt",
        super::super::events::prompt_room(input),
        input.prompt.chars().count() as u64,
    )?;
    limit(
        "max_automation_worktree_cwd",
        MAX_AUTOMATION_WORKTREE_CWD,
        bytes(&input.worktree_cwd),
    )?;
    limit(
        "max_automation_folder_id",
        MAX_AUTOMATION_FOLDER_ID,
        bytes(&input.session_folder_id),
    )?;
    limit(
        "max_trigger_event",
        MAX_TRIGGER_EVENT,
        bytes(&input.trigger_event),
    )?;
    if let Some(title) = &input.title {
        if title.trim().is_empty() {
            return Err(invalid("The automation's title is blank."));
        }
        limit(
            "session_title_chars",
            SESSION_TITLE_CHARS,
            title.chars().count() as u64,
        )?;
    }
    if input
        .mascot
        .as_deref()
        .is_some_and(|mascot| !minicode_sessions::is_mascot_id(mascot))
    {
        return Err(invalid(
            "The automation's mascot is 1 to 32 of lowercase letters, digits or '-'.",
        ));
    }
    if input
        .worktree_base
        .as_deref()
        .is_some_and(|base| base.trim().is_empty() || base.contains('\0'))
    {
        return Err(invalid(
            "The automation's worktreeBase is blank or holds NUL.",
        ));
    }
    if !matches!(
        input.agent_mode,
        None | Some(AgentModeSetting::Orchestrate | AgentModeSetting::Off)
    ) {
        return Err(invalid("The automation's agentMode is orchestrate or off."));
    }
    if !known.harnesses.contains(&input.harness) {
        return Err(invalid(
            "The automation's harness isn't one this daemon knows.",
        ));
    }
    super::super::targets::check_fallback_models(
        input.fallback_models.as_deref().unwrap_or_default(),
        known,
    )?;
    super::super::targets::check_new_chat_options(input)?;
    super::super::targets::check_modes(input)?;
    if !(0..=MAX_GRACE_MINUTES).contains(&input.missed_run_grace_minutes) {
        return Err(invalid(
            "The missed-run grace period is 0 to 43200 minutes.",
        ));
    }
    let top_level = AutomationTrigger {
        id: String::new(),
        kind: input.trigger_kind,
        event: input.trigger_event.clone(),
        schedule_kind: input.schedule_kind,
        minute: input.minute,
        time: input.time.clone(),
        day_of_week: input.day_of_week,
        cron: input.cron.clone(),
        repos: Vec::new(),
        repo: String::new(),
        branch: String::new(),
        actor: "anyone".to_owned(),
        labels: Vec::new(),
        ignore_bots: false,
        ignore_drafts: false,
    };
    validate_trigger(&top_level)?;
    super::super::events::validate_event_trigger(forges, &top_level)?;
    if input.triggers.is_empty() {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            "The automation's triggers must contain at least one trigger.",
        )
        .with_reason("invalid_trigger"));
    }
    limit(
        "max_automation_triggers",
        MAX_AUTOMATION_TRIGGERS,
        input.triggers.len() as u64,
    )?;
    for trigger in &input.triggers {
        validate_trigger(trigger)?;
        super::super::events::validate_event_trigger(forges, trigger)?;
    }
    let refused = if input.name.trim().is_empty() {
        Some("Automation name is required and must be under 200 characters.")
    } else if input.prompt.trim().is_empty() {
        Some("Automation prompt is required.")
    } else if input.cwd.trim().is_empty() {
        Some("Choose a project for this automation.")
    } else if input.workspace_mode == AutomationWorkspaceMode::Existing
        && input.worktree_cwd.trim().is_empty()
    {
        Some("Choose an existing worktree for this automation.")
    } else {
        None
    };
    if let Some(message) = refused {
        return Err(BackendError::new(ErrorCode::BadRequest, message));
    }
    remote_target(input)?;
    if input.target_session_id.is_some() {
        let refused = if is_remote(&input.cwd) {
            Some("cwd must be a project on this computer when targetSessionId is set.")
        } else {
            None
        };
        if let Some(message) = refused {
            return Err(invalid(message));
        }
    }
    if is_remote(&input.cwd)
        && automation_triggers(input)
            .iter()
            .any(|trigger| trigger.kind != AutomationTriggerKind::Time)
    {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            "Inbox triggers need a project on this computer. The Inbox does not watch projects \
             on remote machines.",
        ));
    }
    Ok(())
}

pub(crate) fn upsert(
    tx: &Transaction<'_>,
    input: AutomationUpsert,
    app: AppId,
    must_exist: bool,
    now: i64,
    zone: &TimeZone,
) -> Result<Automation, BackendError> {
    let previous = if must_exist {
        Some(get_owned(tx, &input.id, app)?)
    } else {
        match find(tx, &input.id)? {
            Some(previous) if previous.app != app => return Err(not_found(&input.id)),
            previous => previous,
        }
    };
    if previous.is_none() {
        below_automation_limit(tx, app)?;
    }
    let triggers = automation_triggers(&input);
    let next_run_at = if !input.enabled {
        None
    } else if let Some(previous) = &previous
        && let Some(next) = previous.next_run_at
        && same_time_triggers(&automation_triggers(&previous.definition), &triggers)?
    {
        Some(next)
    } else {
        next_triggers_run_at(&triggers, zone, now)?
    };
    let mut automation = normalized(input, app, previous.clone(), now, next_run_at);
    super::super::targets::saved(previous.as_ref(), &mut automation);
    write_automation(tx, &automation)?;
    if !automation.definition.enabled {
        cancel_waiting(tx, &automation.definition.id, now)?;
        return find(tx, &automation.definition.id)?
            .ok_or_else(|| not_found(&automation.definition.id));
    }
    Ok(automation)
}

pub(crate) fn cancel_waiting(tx: &Transaction<'_>, id: &str, now: i64) -> Result<(), BackendError> {
    let waiting: Vec<String> = tx
        .prepare_cached(
            "SELECT id FROM automation_runs WHERE automation_id = ?1 AND status = 'waiting'",
        )
        .map_err(sql)?
        .query_map([id], |row| row.get(0))
        .map_err(sql)?
        .collect::<Result<_, _>>()
        .map_err(sql)?;
    for run in &waiting {
        move_waiting(
            tx,
            run,
            AutomationRunStatus::Cancelled,
            Some(TURNED_OFF),
            now,
        )?;
    }
    Ok(())
}

pub(super) fn below_automation_limit(tx: &Transaction<'_>, app: AppId) -> Result<(), BackendError> {
    let saved: i64 = tx
        .prepare_cached("SELECT count(*) FROM automations WHERE app = ?1")
        .map_err(sql)?
        .query_row([app.as_str()], |row| row.get(0))
        .map_err(sql)?;
    let actual = saved.unsigned_abs().saturating_add(1);
    if actual > MAX_AUTOMATIONS {
        return Err(BackendError::limit(
            LimitExceeded {
                name: "max_automations",
                limit: MAX_AUTOMATIONS,
                actual,
            },
            "Delete an automation before saving a new one:",
        ));
    }
    Ok(())
}

pub(super) fn normalized(
    input: AutomationUpsert,
    app: AppId,
    previous: Option<Automation>,
    now: i64,
    next_run_at: Option<i64>,
) -> Automation {
    let triggers = automation_triggers(&input)
        .into_iter()
        .map(|trigger| {
            let actor = trigger.actor.trim();
            AutomationTrigger {
                id: if trigger.id.trim().is_empty() {
                    Uuid::new_v4().to_string()
                } else {
                    trigger.id.clone()
                },
                event: trigger.event.trim().to_owned(),
                repo: trigger.repo.trim().to_owned(),
                branch: trigger.branch.trim().to_owned(),
                actor: if actor.is_empty() { "anyone" } else { actor }.to_owned(),
                repos: trigger
                    .repos
                    .iter()
                    .map(|repo| repo.trim())
                    .filter(|repo| !repo.is_empty())
                    .map(str::to_owned)
                    .collect(),
                labels: trigger
                    .labels
                    .iter()
                    .map(|label| label.trim())
                    .filter(|label| !label.is_empty())
                    .map(str::to_owned)
                    .collect(),
                ..trigger
            }
        })
        .collect();
    let existing = input.workspace_mode == AutomationWorkspaceMode::Existing;
    let definition = AutomationUpsert {
        triggers,
        name: input.name.trim().to_owned(),
        trigger_event: input.trigger_event.trim().to_owned(),
        worktree_cwd: if existing {
            input.worktree_cwd.trim().to_owned()
        } else {
            String::new()
        },
        session_folder_id: input.session_folder_id.trim().to_owned(),
        ..input
    };
    match previous {
        Some(previous) => Automation {
            definition,
            next_run_at,
            updated_at: now,
            ..previous
        },
        None => Automation {
            definition,
            app,
            next_run_at,
            last_run_at: None,
            last_run_status: None,
            last_run_error: None,
            last_session_id: None,
            last_session_environment_id: None,
            created_at: now,
            updated_at: now,
            target_session: None,
            failure: None,
            pause_cause: None,
            failed_in_a_row: 0,
            status: AutomationStatus::Ok,
            run_in_progress: false,
            issue: None,
        },
    }
}

pub(crate) fn is_remote(cwd: &str) -> bool {
    cwd.starts_with("remote://")
}

pub(crate) fn refuse_remote(conn: &Connection, id: &str, app: AppId) -> Result<(), BackendError> {
    match owned(conn, id, app)? {
        Some(automation) if is_remote(&automation.definition.cwd) => Err(device_direct_only()),
        _ => Ok(()),
    }
}
