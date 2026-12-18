import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { loginUsageSource, usageSlot, usageSourceKey, type AccountsEntries } from '@minicode/core';
import type { AccountPlace, AccountView, HostSessionSummary, UsageReport } from '@minicode/protocol';
import type { HomeRow } from '../data/sessionIndex';
import { buildWidgetSnapshot, hexColor, WIDGET_SESSION_LIMIT, type SnapshotMachine } from './snapshot';

const NOW = Date.UTC(2026, 10, 3, 9, 41);
const MIN = 60_000;
const FIXTURE = join(__dirname, '__fixtures__', 'snapshot.json');

type Kind = 'idle' | 'unseen' | 'needs' | 'failed' | 'working';
function row(id: string, kind: Kind, minutesAgo: number, extra: Partial<HostSessionSummary> = {}): HomeRow {
  const updatedAt = NOW - minutesAgo * MIN;
  const turn = kind === 'failed' ? { state: 'failed', error: 'linuxdeploy is missing\nexit 1' } : { state: 'settled' };
  const session = {
    id, title: `Session ${id}`, projectId: 'p1', cwd: '/Users/dev/minicode-backend', harness: 'claude', model: 'opus', revision: 1, runtimeMode: 'default', createdAt: updatedAt - 10 * MIN, updatedAt,
    status: kind === 'working' ? 'running' : 'idle',
    seenAt: kind === 'idle' ? updatedAt + 1 : updatedAt - 1,
    latestTurn: turn,
    ...(kind === 'needs' ? { needsInput: true, attention: { kind: 'approval', title: 'Bash: pnpm db:rotate --env staging' } } : {}),
    ...extra,
  } as unknown as HostSessionSummary;
  return { kind: 'row', key: id, machine: 'mac', session, fresh: false };
}

const PLACES = [{ id: 'place-1', harness: 'claude', spawnable: true }] as unknown as AccountPlace[];
const LOGIN = { id: 'login-1', provider: 'claude', kind: 'oauth', placeIds: ['place-1'], identity: { email: 'ada@example.com', plan: 'max_20x' }, status: 'ok' } as unknown as AccountView;
const FABLE_WINDOWS = [
  { kind: 'modelWeekly', label: 'Fable weekly', model: 'Fable', usedPercent: 24, resetsAt: NOW + 3 * 1440 * MIN },
  { kind: 'weekly', label: 'Weekly', usedPercent: 72.4, resetsAt: NOW + 3 * 1440 * MIN },
  { kind: 'session', label: '5-hour', usedPercent: 91, resetsAt: NOW + 99 * MIN },
];
function claudeAccounts(windows: readonly object[] = FABLE_WINDOWS, read: Partial<UsageReport> = {}): { accounts: AccountsEntries; usage: Record<string, UsageReport> } {
  const key = usageSourceKey(loginUsageSource('claude', LOGIN.id, usageSlot(LOGIN, PLACES)));
  const report = { windows, resets: [], ...read } as unknown as UsageReport;
  return { accounts: { claude: { snapshot: { accounts: [LOGIN], places: PLACES }, error: null } } as unknown as AccountsEntries, usage: { [key]: report } };
}

function machine(rows: HomeRow[], extra: Partial<SnapshotMachine> = {}): SnapshotMachine {
  return { id: 'mac', name: 'MacBook Pro', offline: false, rows, projects: [], accounts: {}, usage: {}, labels: { 'account:login-1': 'Main' }, ...extra };
}

/** Mock 27's order: needs you newest first, then failed, finished, working; idle never shows. */
function caseA() {
  return buildWidgetSnapshot({ now: NOW, clock: '24h', working: '#459BF7', machines: [machine(
    [row('idle', 'idle', 1), row('unseen', 'unseen', 8), row('needs-old', 'needs', 20), row('failed', 'failed', 21), row('working', 'working', 3), row('needs-new', 'needs', 2)],
    claudeAccounts(),
  )] });
}

// Source: mock 27 and the plan's "Session scope and order". Defects: idle rows counted or shown,
// a status out of the app's priority order, or needs-you sorted oldest first.
test('sessions follow the app priority order and counts skip idle', () => {
  const snapshot = caseA();
  expect(snapshot.sessions.map(session => [session.id, session.status])).toEqual([
    ['needs-new', 'needs'], ['needs-old', 'needs'], ['failed', 'failed'], ['working', 'working'], ['unseen', 'finished'],
  ]);
  expect(snapshot.counts).toEqual({ needs: 2, failed: 1, finished: 1, working: 1 });
  expect(snapshot.sessions[0]!.detail).toBe('Bash: pnpm db:rotate --env staging');
  expect(snapshot.sessions[2]!.detail).toBe('linuxdeploy is missing');
  expect(snapshot.sessions[0]!.mascot?.rest).toHaveLength(8);
});

test('a row Home still shows as Working after its turn reaches the widget as finished', () => {
  const held: HomeRow = { ...row('ended', 'unseen', 1), status: 'working', liveStatus: 'unseen' };
  const snapshot = buildWidgetSnapshot({ now: NOW, clock: '24h', working: '#459BF7', machines: [machine([held])] });
  expect(snapshot.sessions.map(session => session.status)).toEqual(['finished']);
  expect(snapshot.counts).toEqual({ needs: 0, failed: 0, finished: 1, working: 0 });
});

// Defect: counts computed from the capped list, so the blocks undercount a busy machine.
test('the session list caps at its limit while counts cover every row', () => {
  const rows = Array.from({ length: 15 }, (_, i) => row(`w${i}`, 'working', i));
  const snapshot = buildWidgetSnapshot({ now: NOW, clock: '24h', working: '#459BF7', machines: [machine(rows)] });
  expect(snapshot.sessions).toHaveLength(WIDGET_SESSION_LIMIT);
  expect(snapshot.counts.working).toBe(15);
});

// Defect: an unreachable machine's stale rows mixed into a reachable one's live blocks, as Home never does.
test("beside a reachable machine, an offline one keeps its logins but none of its sessions", () => {
  const offline = machine([row('needs', 'needs', 2)], { id: 'vm', name: 'build-vm', offline: true, ...claudeAccounts() });
  const snapshot = buildWidgetSnapshot({ now: NOW, clock: '24h', working: '#459BF7', machines: [machine([row('working', 'working', 1)]), offline] });
  expect(snapshot.sessions.map(session => session.id)).toEqual(['working']);
  expect(snapshot.counts).toEqual({ needs: 0, failed: 0, finished: 0, working: 1 });
  expect(snapshot.machines[1]).toMatchObject({ offline: true });
  expect(snapshot.machines[1]!.logins).toHaveLength(1);
});

// Source: owner, mock 27 Offline › Top row, All offline: the last known blocks stay, drawn grey. Defect: every machine offline empties the widget.
test("with every machine offline, the last known sessions stay", () => {
  const snapshot = buildWidgetSnapshot({ now: NOW, clock: '24h', working: '#459BF7', machines: [machine([row('needs', 'needs', 2), row('failed', 'failed', 1)], { offline: true })] });
  expect(snapshot.sessions.map(session => session.id)).toEqual(['needs', 'failed']);
  expect(snapshot.counts).toEqual({ needs: 1, failed: 1, finished: 0, working: 0 });
});

// Source: mock 28, rings outside in: session, weekly, model. Defects: windows in served order, a
// fractional percent, the label key ignored, or the plan not shown as the app names it.
test("a login's windows come session, weekly, model with its letter and plan", () => {
  const login = caseA().machines[0]!.logins[0]!;
  expect(login).toMatchObject({ name: 'Main', letter: 'M', plan: 'Ultra', provider: 'claude' });
  expect(login.windows.map(window => [window.short, window.used])).toEqual([['s', 91], ['w', 72], ['f', 24]]);
});

// Source: review finding 1; the daemon names model windows Sonnet, Opus, Fable (backend meters.rs).
// Defect: Sonnet's ring and the session ring share `s`, so the reader cannot tell them apart and the
// widget's rings, keyed by the letter, collide.
test("a model window whose letter is taken gets a longer one", () => {
  const sonnet = claudeAccounts([
    { kind: 'session', label: '5-hour', usedPercent: 40 },
    { kind: 'modelWeekly', label: 'Sonnet weekly', model: 'Sonnet', usedPercent: 10 },
    { kind: 'modelWeekly', label: 'Sonnet 5 weekly', model: 'Sonnet 5', usedPercent: 5 },
  ]);
  const login = buildWidgetSnapshot({ now: NOW, clock: '24h', working: '#459BF7', machines: [machine([], sonnet)] }).machines[0]!.logins[0]!;
  expect(login.windows.map(window => window.short)).toEqual(['s', 'so', 'son']);
});

const usageLogin = (read: Partial<UsageReport>) => buildWidgetSnapshot({ now: NOW, clock: '24h', working: '#459BF7', machines: [machine([], claudeAccounts(FABLE_WINDOWS, read))] }).machines[0]!.logins[0]!;
const EXPIRED = { reason: 'signInExpired', message: 'Claude refused the current access token (401 token_expired)' } as const;

test.each([
  ['subscriptionPaused', 'Subscription paused until its unpaid invoice is paid'],
  ['creditsExhausted', 'Your workspace is out of credits. Add credits to continue.'],
] as const)('a blocked account (%s) shows its message and no rings', (reason, message) => {
  const login = usageLogin({ fetchedAt: NOW, failure: { reason, message } });
  expect(login.windows).toEqual([]);
  expect(login.note).toBe(message);
});

test('a failed read older than the five-hour session window shows a dated warning and no rings', () => {
  const login = usageLogin({ fetchedAt: NOW - 6 * 60 * MIN, retryAt: NOW + 4 * MIN, failure: EXPIRED });
  expect(login.windows).toEqual([]);
  expect(login.note).toMatch(/^Usage could not be read since .+: Claude refused the current access token \(401 token_expired\)\.$/);
});

test('a recent failed read keeps its rings', () => {
  const login = usageLogin({ fetchedAt: NOW - 18 * MIN, failure: EXPIRED });
  expect(login.windows.map(window => window.short)).toEqual(['s', 'w', 'f']);
  expect(login).not.toHaveProperty('note');
});

// Defect: a color form the widgets cannot parse reaching the snapshot.
test.each([['#459BF7', '#459bf7'], ['rgb(69, 155, 247)', '#459bf7'], ['rgba(69, 155, 247, 0.5)', '#459bf7'], ['hsl(211 92% 62%)', '#459bf7']])('%s is written as %s', (css, hex) => {
  expect(hexColor(css)).toBe(hex);
});

test('no machines reads as not paired', () => {
  expect(buildWidgetSnapshot({ now: NOW, clock: '24h', working: '#459BF7', machines: [] })).toMatchObject({ paired: false, sessions: [], machines: [] });
});

// The Swift contract check decodes this committed fixture. Defect: the builder's shape drifting
// from what Snapshot.swift decodes while both sides' own tests stay green.
test('the committed fixture is what the builder writes', () => {
  const written = `${JSON.stringify(caseA(), null, 2)}\n`;
  if (process.env.UPDATE_WIDGET_FIXTURE === '1') writeFileSync(FIXTURE, written);
  expect(readFileSync(FIXTURE, 'utf8')).toBe(written);
});

test("a read that names another known login draws no rings for this one", () => {
  const other = { ...LOGIN, id: 'login-2', identityKey: 'claude/other', placeIds: [] } as unknown as AccountView;
  const swapped = claudeAccounts(FABLE_WINDOWS, { identityKey: 'claude/other' });
  const claude = swapped.accounts.claude!;
  const accounts = { claude: { ...claude, snapshot: { ...claude.snapshot!, accounts: [LOGIN, other] } } } as AccountsEntries;
  const [login] = buildWidgetSnapshot({ now: NOW, clock: '24h', working: '#459BF7', machines: [machine([], { ...swapped, accounts })] }).machines[0]!.logins;
  expect(login).toMatchObject({ id: 'login-1', windows: [] });
});
