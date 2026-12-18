use std::collections::BTreeMap;

use minicode_app_client::rules::automations::{
    Schedule, apply_triggers, automation_filter_labels, automation_schedule_label,
    automation_scope_labels, automation_trigger_label, time_trigger,
};
use minicode_app_client::rules::time::{ClockFormat, DateText};
use minicode_protocol::HarnessId;
use minicode_protocol::automations::{
    AutomationScheduleKind, AutomationTrigger, AutomationTriggerKind, AutomationUpsert,
    AutomationWorkspaceMode,
};

pub const CUSTOM_SCHEDULE: &str = "Custom schedule";

pub fn is_custom_schedule(triggers: &[AutomationTrigger]) -> bool {
    triggers.len() > 1
        || triggers.iter().any(|trigger| {
            trigger.kind != AutomationTriggerKind::Time
                || trigger.schedule_kind == AutomationScheduleKind::Cron
        })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoutineCondition {
    pub label: String,
    pub details: Vec<String>,
}

pub fn routine_conditions(
    triggers: &[AutomationTrigger],
    clock: ClockFormat,
    text: &dyn DateText,
) -> Vec<RoutineCondition> {
    triggers
        .iter()
        .map(|trigger| RoutineCondition {
            label: automation_trigger_label(trigger, clock, text),
            details: automation_scope_labels(trigger)
                .into_iter()
                .chain(automation_filter_labels(trigger))
                .collect(),
        })
        .collect()
}

pub fn routine_schedule_label(
    routine: &AutomationUpsert,
    clock: ClockFormat,
    text: &dyn DateText,
) -> String {
    if !is_custom_schedule(&routine.triggers) {
        return automation_schedule_label(&Schedule::of_automation(routine), clock, text);
    }
    routine_conditions(&routine.triggers, clock, text)
        .into_iter()
        .map(|condition| {
            std::iter::once(condition.label)
                .chain(condition.details)
                .collect::<Vec<_>>()
                .join(" · ")
        })
        .collect::<Vec<_>>()
        .join(" or ")
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScheduleChange {
    pub kind: Option<AutomationScheduleKind>,
    pub minute: Option<i64>,
    pub time: Option<String>,
    pub day_of_week: Option<i64>,
}

pub fn with_routine_schedule(draft: &AutomationUpsert, change: ScheduleChange) -> AutomationUpsert {
    let mut next = draft.clone();
    if let Some(kind) = change.kind {
        next.schedule_kind = kind;
    }
    if let Some(minute) = change.minute {
        next.minute = minute;
    }
    if let Some(time) = change.time {
        next.time = time;
    }
    if let Some(day) = change.day_of_week {
        next.day_of_week = day;
    }
    if is_custom_schedule(&draft.triggers) {
        next.triggers = Vec::new();
    }
    next
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewRoutine {
    pub home_session_id: String,
    pub home_cwd: String,
    pub harness: HarnessId,
    pub model: String,
    pub model_settings: BTreeMap<String, String>,
}

pub fn routine_upsert(
    draft: &AutomationUpsert,
    created: Option<&NewRoutine>,
    new_id: &mut dyn FnMut() -> String,
) -> AutomationUpsert {
    let mut synced = draft.clone();
    if !is_custom_schedule(&draft.triggers) {
        let id = draft
            .triggers
            .iter()
            .find(|trigger| trigger.kind == AutomationTriggerKind::Time)
            .map(|trigger| trigger.id.clone())
            .unwrap_or_else(&mut *new_id);
        apply_triggers(
            &mut synced,
            vec![time_trigger(id, &Schedule::of_automation(draft))],
        );
    }
    let created = match created {
        Some(created) if synced.id.is_empty() => created,
        _ => return synced,
    };
    AutomationUpsert {
        id: new_id(),
        harness: created.harness,
        model: created.model.clone(),
        model_settings: created.model_settings.clone(),
        cwd: created.home_cwd.clone(),
        workspace_mode: AutomationWorkspaceMode::Current,
        reuse_session: false,
        target_session_id: Some(created.home_session_id.clone()),
        worktree_cwd: String::new(),
        session_folder_id: String::new(),
        ..synced
    }
}
