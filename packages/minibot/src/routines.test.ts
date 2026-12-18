import { applyTriggers, createAutomationTrigger, newAutomationDraft, type AutomationDraft, type AutomationTrigger } from '@minicode/core';
import { routineConditions, routineScheduleLabel, routineUpsert, withRoutineSchedule } from './index';

const routine = (triggers: AutomationTrigger[]): AutomationDraft => ({ ...applyTriggers(newAutomationDraft('/synthetic/home'), triggers), id: 'routine-1', name: 'Watch', prompt: 'Look at it' });
const cron = createAutomationTrigger('time', 'cron', { id: 'cron', scheduleKind: 'cron', cron: '0 9 * * 1-5' });
const pullRequests = createAutomationTrigger('github', 'pull_request_opened', { id: 'prs', repos: ['acme/app'], branch: 'main', actor: 'alice', labels: ['bug'], ignoreBots: true, ignoreDrafts: true });

test('a cron routine reads as its expression, not as a custom schedule', () => {
  expect(routineScheduleLabel(routine([cron]), '24h')).toBe('Cron 0 9 * * 1-5');
});

test('a forge routine reads with its event, repository, branch and every filter it narrows by', () => {
  expect(routineConditions(routine([pullRequests]).triggers, '24h')).toEqual([{ label: 'Pull request opened', details: ['Repository acme/app', 'Branch main', 'Author alice', 'Labels bug', 'Ignores bots', 'Ignores drafts'] }]);
  expect(routineScheduleLabel(routine([pullRequests]), '24h')).toBe('Pull request opened · Repository acme/app · Branch main · Author alice · Labels bug · Ignores bots · Ignores drafts');
});

test('a routine with several triggers names each, and an unsupported kind reads as unsupported', () => {
  const unknown = createAutomationTrigger('unknown', '', { id: 'other', scheduleKind: 'daily', time: '07:30' });
  expect(routineScheduleLabel(routine([cron, unknown]), '24h')).toBe('Cron 0 9 * * 1-5 or Unsupported trigger');
});

test('a schedule the form can express keeps its ordinary wording', () => {
  const daily = createAutomationTrigger('time', 'daily', { id: 'clock', scheduleKind: 'daily', time: '07:30' });
  expect(routineScheduleLabel(routine([daily]), '12h')).toBe('Daily at 7:30 AM');
  expect(routineConditions(routine([daily]).triggers, '12h')).toEqual([{ label: 'Daily at 7:30 AM', details: [] }]);
});

test("a rename, a new prompt or a pause saves the routine's triggers exactly as they were", () => {
  const saved = routineUpsert({ ...routine([cron, pullRequests]), name: 'Renamed', prompt: 'Something else', enabled: false });
  expect(saved).toMatchObject({ id: 'routine-1', name: 'Renamed', prompt: 'Something else', enabled: false });
  expect(saved.triggers).toEqual([
    { id: 'cron', kind: 'time', event: 'cron', scheduleKind: 'cron', minute: 0, time: '09:00', dayOfWeek: 1, cron: '0 9 * * 1-5', repos: [], repo: '', branch: '', actor: 'anyone', labels: [], ignoreBots: false, ignoreDrafts: false },
    { id: 'prs', kind: 'github', event: 'pull_request_opened', scheduleKind: 'weekdays', minute: 0, time: '09:00', dayOfWeek: 1, repos: ['acme/app'], repo: '', branch: 'main', actor: 'alice', labels: ['bug'], ignoreBots: true, ignoreDrafts: true },
  ]);
});

test('picking Daily replaces a custom schedule with one daily time trigger', () => {
  const picked = withRoutineSchedule(routine([cron, pullRequests]), { scheduleKind: 'daily' });
  const saved = routineUpsert({ ...picked, time: '06:45' });
  expect(saved).toMatchObject({ scheduleKind: 'daily', time: '06:45' });
  expect(saved.triggers).toEqual([expect.objectContaining({ kind: 'time', event: 'daily', scheduleKind: 'daily', time: '06:45' })]);
  expect(saved.triggers).toHaveLength(1);
});
