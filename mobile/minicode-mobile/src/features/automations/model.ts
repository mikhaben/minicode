import {
  AUTOMATION_EVENTS, AUTOMATION_WEEKDAYS, applyTriggers, automationRunFallbackLine, formatAutomationRunDuration, formatClockText, projectForCwd,
  type Automation, type AutomationDraft, type AutomationMention, type AutomationRun, type AutomationRunStatus, type AutomationScheduleKind, type AutomationTrigger, type ClockFormat,
  automationTriggerLabel,
} from '@minicode/core';
import type { AutomationTriggerKind, AutomationUpsert, HostProject } from '@minicode/protocol';


export const SCHEDULES: readonly { kind: AutomationScheduleKind; label: string }[] = [
  { kind: 'hourly', label: 'Every hour' }, { kind: 'daily', label: 'Every day' }, { kind: 'weekdays', label: 'Weekdays' }, { kind: 'weekly', label: 'Every week' },
];
export type EventProvider = 'github' | 'gitlab';
const pad2 = (value: number) => String(value).padStart(2, '0');
export const isTimeTrigger = (trigger: Pick<AutomationTrigger, 'kind'>) => trigger.kind === 'time';

/** A trigger as the mockup words it (`trigText`): "Weekdays at 09:00", "Mondays at 9:00 AM", "Every hour at :15", or the event. */
export function triggerText(trigger: AutomationTrigger, clock: ClockFormat, short = false): string {
  if (!isTimeTrigger(trigger) || trigger.scheduleKind === 'cron') return automationTriggerLabel(trigger, clock);
  if (trigger.scheduleKind === 'hourly') return `${short ? 'Hourly' : 'Every hour'} at :${pad2(trigger.minute)}`;
  const time = formatClockText(trigger.time, clock);
  if (trigger.scheduleKind === 'weekly') return `${AUTOMATION_WEEKDAYS[trigger.dayOfWeek] ?? 'Monday'}s at ${time}`;
  const label = short && trigger.scheduleKind === 'daily' ? 'Daily' : SCHEDULES.find(item => item.kind === trigger.scheduleKind)?.label ?? 'Every day';
  return `${label} at ${time}`;
}

/** The daemon's next scheduled instant, none while off or waiting only for events. */
export function nextRunOf(automation: Pick<Automation, 'enabled' | 'nextRunAt'> & { triggers: readonly AutomationTrigger[] }): number | undefined {
  return automation.enabled && automation.triggers.some(isTimeTrigger) ? automation.nextRunAt : undefined;
}
/** "in 12m", "in 5h", "in 2d" (mockup `inRel`). */
export function inRelative(at: number, now: number): string {
  const minutes = Math.round((at - now) / 60000);
  if (minutes < 60) return `in ${Math.max(1, minutes)}m`;
  if (minutes < 1440) return `in ${Math.round(minutes / 60)}h`;
  return `in ${Math.round(minutes / 1440)}d`;
}

export type RunTone = 'green' | 'red' | 'live' | 'grey';
const RUN: Record<AutomationRunStatus, { tone: RunTone; label: string }> = {
  waiting: { tone: 'grey', label: 'Waiting' },
  succeeded: { tone: 'green', label: 'Succeeded' }, failed: { tone: 'red', label: 'Failed' }, running: { tone: 'live', label: 'Running' },
  pending: { tone: 'live', label: 'Pending' }, skipped: { tone: 'grey', label: 'Skipped' }, cancelled: { tone: 'grey', label: 'Cancelled' },
  interrupted: { tone: 'grey', label: 'Interrupted' }, unknown: { tone: 'grey', label: 'Unknown' },
};
export function runStatus(status: AutomationRunStatus): { tone: RunTone; label: string } { return RUN[status] ?? RUN.unknown; }
export const isLive = (status?: AutomationRunStatus) => status === 'pending' || status === 'running';

/** A run's second line (mockup `runDetail`): how it started, then its state, error, missed count or duration. */
export function runDetail(run: AutomationRun, now: number): string {
  const item = run.linkedWorkItem;
  const how = run.trigger === 'event' ? (item ? `#${item.number} · ${item.repo}` : AUTOMATION_EVENTS[run.eventKind as EventProvider]?.find(entry => entry.event === run.event)?.label ?? 'Event')
    : run.trigger === 'manual' ? 'Run now' : 'Scheduled';
  if (isLive(run.status)) return `${how} · running`;
  if (run.status === 'skipped' && run.missed) {
    const count = `${run.missed.count}${run.missed.capped ? '+' : ''}`;
    if (run.error) return run.missed.count > 1 ? `Skipped ${count} times: ${run.error}` : run.error;
    return `Missed ${count} run${run.missed.count === 1 ? '' : 's'}`;
  }
  if (run.error) return run.status === 'cancelled' ? `Cancelled · ${run.error}` : run.error;
  const ended = run.status === 'cancelled' || run.status === 'interrupted' ? ` · ${run.status}` : '';
  const switched = automationRunFallbackLine(run);
  return `${how}${ended}${switched ? ` · ${switched}` : ''} · ${formatAutomationRunDuration(run, now)}`;
}

/** Where an automation's project is: its own machine (`env` absent) or one of that machine's SSH machines, `remote://<env>/<path>`. */
export function placeOf(cwd: string): { env?: string; path: string } {
  const match = /^remote:\/\/([^/]+)\/(.*)$/.exec(cwd);
  return match ? { env: match[1], path: `/${match[2]}` } : { path: cwd };
}
export function projectOf(projects: readonly HostProject[], cwd: string): HostProject | undefined {
  return projectForCwd(projects, placeOf(cwd).path);
}

function wireKind(kind: string): AutomationTriggerKind {
  return kind === 'time' || kind === 'github' || kind === 'gitlab' ? kind : 'unknown';
}
/** The definition `automations.upsert` takes for a draft, as the desktop saves it (its saveAutomation). */
export function toUpsert(draft: AutomationDraft): AutomationUpsert {
  const synced = applyTriggers(draft, draft.triggers);
  return {
    ...synced,
    id: synced.id ?? crypto.randomUUID(),
    triggerKind: wireKind(synced.triggerKind),
    triggers: synced.triggers.map(trigger => ({ ...trigger, kind: wireKind(trigger.kind) })),
  };
}

export const NEW_AUTOMATION_REQUEST = 'Create an automation that ';
export function automationChangeRequest(automation: Pick<Automation, 'id' | 'name'>): { text: string; automations: AutomationMention[] } {
  return { text: `Change @@${automation.name} so that `, automations: [{ id: automation.id, name: automation.name }] };
}
