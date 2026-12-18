import { applyTriggers, automationFilterLabels, automationScheduleLabel, automationScopeLabels, automationTriggerLabel, createAutomationTrigger, type Automation, type AutomationDraft, type AutomationTrigger, type ClockFormat } from '@minicode/core';
import type { AutomationTriggerKind, AutomationUpsert, HostSessionSummary, MinibotHome } from '@minicode/protocol';

/** A schedule the routine form's one time trigger can't express, which only an agent or another client can set. */
export function isCustomSchedule(triggers: readonly AutomationTrigger[]): boolean {
  return triggers.length > 1 || triggers.some(trigger => trigger.kind !== 'time' || trigger.scheduleKind === 'cron');
}

export type RoutineCondition = { label: string; details: string[] };

export function routineConditions(triggers: readonly AutomationTrigger[], clock: ClockFormat): RoutineCondition[] {
  return triggers.map(trigger => ({ label: automationTriggerLabel(trigger, clock), details: [...automationScopeLabels(trigger), ...automationFilterLabels(trigger)] }));
}

export function routineScheduleLabel(routine: Pick<Automation, 'triggers' | 'scheduleKind' | 'minute' | 'time' | 'dayOfWeek' | 'cron'>, clock: ClockFormat): string {
  if (!isCustomSchedule(routine.triggers)) return automationScheduleLabel(routine, clock);
  return routineConditions(routine.triggers, clock).map(condition => [condition.label, ...condition.details].join(' · ')).join(' or ');
}

/** The form's schedule choice: on a custom schedule it replaces the triggers, as the user asked for. */
export function withRoutineSchedule(draft: AutomationDraft, change: Partial<Pick<AutomationDraft, 'scheduleKind' | 'minute' | 'time' | 'dayOfWeek'>>): AutomationDraft {
  return { ...draft, ...change, triggers: isCustomSchedule(draft.triggers) ? [] : draft.triggers };
}

const wireKind = (kind: string): AutomationTriggerKind => kind === 'time' || kind === 'github' || kind === 'gitlab' ? kind : 'unknown';

/** Where a new routine sends its prompt, and the home's current agent it records (D-R). */
export type NewRoutine = { home: Pick<MinibotHome, 'sessionId' | 'cwd'>; agent: Pick<HostSessionSummary, 'harness' | 'model' | 'modelSettings'> };

/**
 * What a routine saves. A saved one keeps every field the form doesn't edit, an agent's included,
 * and only a schedule the form can express is written back as its one time trigger. A draft with no
 * id is a new automation sending into the home session.
 */
export function routineUpsert(draft: AutomationDraft, created?: NewRoutine): AutomationUpsert {
  const time = draft.triggers.find(trigger => trigger.kind === 'time');
  const synced = isCustomSchedule(draft.triggers) ? draft
    : applyTriggers(draft, [createAutomationTrigger('time', draft.scheduleKind, { ...(time ? { id: time.id } : {}), scheduleKind: draft.scheduleKind, minute: draft.minute, time: draft.time, dayOfWeek: draft.dayOfWeek })]);
  const wire = { ...synced, triggerKind: wireKind(synced.triggerKind), triggers: synced.triggers.map(trigger => ({ ...trigger, kind: wireKind(trigger.kind) })) };
  if (synced.id || !created) return { ...wire, id: synced.id ?? crypto.randomUUID() };
  const { home, agent } = created;
  return { ...wire, id: crypto.randomUUID(), harness: agent.harness, model: agent.model, modelSettings: agent.modelSettings ?? {},
    cwd: home.cwd, workspaceMode: 'current', reuseSession: false, targetSessionId: home.sessionId, worktreeCwd: '', sessionFolderId: '' };
}

export const NEW_ROUTINE_REQUEST = 'Help me set up a new routine. Ask me what it should do and when it should run (a schedule, or GitHub or GitLab events). Then create it with minicode-cli automations and show me what you made.';

export function routineChangeRequest(name: string): string {
  return `Change my routine “${name}” so that `;
}
