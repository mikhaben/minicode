import type { LimitWindow } from '@minicode/protocol';
import { limitsLine } from './limitsLine';

const NOW = 1_791_460_000_000;
const MIN = 60_000;

// Owner, 2026-10-13: the session sheet's account limits, short, smallest window first ("s:22 w:22
// f:34 m:22"). Defects: windows out of that order (by kind, whatever order the machine serves) or
// under the wrong letter, a reset that is not the soonest one ahead, a past reset
// counted, spaces inside the duration, unrounded or unclamped percents, or a window kind this build
// doesn't know shown under a made-up letter.
test.each([
  ['weekly and session, the soonest reset', [
    { kind: 'session', usedPercent: 22, resetsAt: NOW + 134 * MIN },
    { kind: 'weekly', usedPercent: 57.4, resetsAt: NOW + 4 * 24 * 60 * MIN },
  ], 's:22% w:57% · resets in 2h14m'],
  ['every window, served in another order', [
    { kind: 'modelWeekly', model: 'Fable', usedPercent: 22, resetsAt: NOW + 3 * 24 * 60 * MIN },
    { kind: 'monthly', usedPercent: 22, resetsAt: NOW + 20 * 24 * 60 * MIN },
    { kind: 'session', usedPercent: 22, resetsAt: NOW + 134 * MIN },
    { kind: 'weekly', usedPercent: 57, resetsAt: NOW + 4 * 24 * 60 * MIN },
  ], 's:22% w:57% f:22% m:22% · resets in 2h14m'],
  ['a model weekly before the month, without a session', [
    { kind: 'monthly', usedPercent: 22, resetsAt: NOW + 20 * 24 * 60 * MIN },
    { kind: 'modelWeekly', model: 'Fable', usedPercent: 34, resetsAt: NOW + 3 * 24 * 60 * MIN },
    { kind: 'weekly', usedPercent: 22, resetsAt: NOW + 4 * 24 * 60 * MIN },
  ], 'w:22% f:34% m:22% · resets in 3d'],
  ['a session and the month only', [
    { kind: 'monthly', usedPercent: 5, resetsAt: NOW + 20 * 24 * 60 * MIN },
    { kind: 'session', usedPercent: 61, resetsAt: NOW + 90 * MIN },
  ], 's:61% m:5% · resets in 1h30m'],
  ['a session window not started yet', [
    { kind: 'weekly', usedPercent: 3, resetsAt: NOW + 26 * 60 * MIN },
    { kind: 'session', usedPercent: 0, resetsAt: null },
  ], 's:0% w:3% · resets in 1d2h'],
  ['a reset already past and none ahead', [
    { kind: 'session', usedPercent: 100.4, resetsAt: NOW - MIN },
  ], 's:100%'],
  ['a reset under an hour', [
    { kind: 'monthly', usedPercent: -2, resetsAt: NOW + 9 * MIN },
  ], 'm:0% · resets in 9m'],
  ['a kind this build does not know', [
    { kind: 'unknown', usedPercent: 40, resetsAt: NOW + MIN },
    { kind: 'weekly', usedPercent: 10, resetsAt: NOW + 90 * MIN },
  ], 'w:10% · resets in 1h30m'],
  ['no windows', [], ''],
] as [string, Pick<LimitWindow, 'kind' | 'model' | 'usedPercent' | 'resetsAt'>[], string][])('%s', (_name, windows, line) => {
  expect(limitsLine(windows, NOW)).toBe(line);
});

// Anthropic removed Ultra's 5-hour limit. Defect: a login with only its week reads "s:0%", or leads with a stray space.
test('a login with only its week has no session part', () => {
  expect(limitsLine([{ kind: 'weekly', usedPercent: 17, resetsAt: NOW + 120 * MIN }], NOW)).toBe('w:17% · resets in 2h');
});
