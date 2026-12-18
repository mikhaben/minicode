import 'expo';
import '../../app/runtime';
import { Linking, StyleSheet } from 'react-native';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import { COMPANY_MARKS, providerMark, resetTime, usageSourceKey } from '@minicode/core';
import { deriveTheme, DEFAULT_APPEARANCE } from '@minicode/theme';
import { HostError, type HostDataSource, type SubscriptionHandlers } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { AccountPlace, AccountsSnapshot, AccountView, ResetOutcome, SignInProgress, UsageReport, UsageSource } from '@minicode/protocol';
import App from '../../../App';
import { navigationRef } from '../../app/AppNavigator';
import { loadPrefsSync } from '../../data/prefs';
import { disposeMachineData } from '../../data/sourceData';
import { closeSheet } from '../../sheets/sheetContext';
import { counted, presentSheets, settle } from '../../testing/home';
import { MOCK_MACHINE, serveDemo, serveMachines } from '../../testing/machines';
import { swipeBack } from '../../testing/navigation';
import { resetLine } from './AccountsPage';
import type { TestInstance } from 'test-renderer';
import { SESSIONS_KEEP_TEXT } from '../../sheets/ConfirmSheet';
import { CODEX_WARNING_TEXT } from '../../sheets/SignInSheets';

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(async () => {
  await act(async () => closeSheet());
  await act(async () => disposeMachineData(MOCK_MACHINE));
  jest.runOnlyPendingTimers(); jest.useRealTimers();
});

/** The demo machine on the app, open on its Accounts page; `signIns` holds each `accounts.signin` subscriber so a test can push progress. */
async function launch(resetAnswer?: ResetOutcome, failFirstStart = false) {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  const started: SignInProgress[] = [];
  const recorded = counted(source, (async (method, params, options) => {
    if (resetAnswer && method === 'usage.codex.consumeResetCredit') return resetAnswer;
    if (method === 'accounts.signin.start' && failFirstStart) {
      failFirstStart = false;
      throw new Error('Sign-in unavailable');
    }
    const result = await source.call(method, params, options);
    if (method === 'accounts.signin.start') started.push(result as SignInProgress);
    return result;
  }) as HostDataSource['call']);
  const signIns: SubscriptionHandlers<'accounts.signin'>[] = [];
  const host: HostDataSource = Object.assign(Object.create(recorded.host) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => {
      if (topic === 'accounts.signin') signIns.push(handlers as SubscriptionHandlers<'accounts.signin'>);
      return recorded.host.subscribe(topic, params, handlers, options);
    }) as HostDataSource['subscribe'],
  });
  serveDemo(host);
  await render(<App />);
  await settle(scheduler);
  await act(async () => { navigationRef.navigate('Accounts', { machine: MOCK_MACHINE }); });
  await settle(scheduler);
  return { scheduler, source, signIns, started, ...recorded };
}
type World = Awaited<ReturnType<typeof launch>>;
async function press(world: World, name: string, role: 'button' | 'radio' = 'button') {
  await fireEvent.press(screen.getByRole(role, { name }));
  await presentSheets();
  await settle(world.scheduler);
}
/** A long press on the login's card, which opens its actions. */
async function openActions(world: { scheduler: World['scheduler'] }, name: string) {
  await fireEvent(screen.getByLabelText(name), 'longPress');
  await presentSheets();
  await settle(world.scheduler);
}
const starts = (world: World) => world.called('accounts.signin.start').map(call => call.params as { provider: string; flow: string });

// Root D09, part 1 D09d. Defect: the phone asking the machine for a loopback sign-in, whose
// browser listener the phone's browser can't reach.
test('the phone starts a code flow, never loopback', async () => {
  const world = await launch();
  await press(world, 'Add account');
  await press(world, 'Claude Code · Browser login');
  expect(screen.getByText('Sign in to Claude Code')).toBeOnTheScreen();
  await act(async () => closeSheet());
  await settle(world.scheduler);
  await press(world, 'Add account');
  await press(world, 'Codex · Browser login');
  expect(screen.getByText(CODEX_WARNING_TEXT)).toBeOnTheScreen();
  expect(starts(world)).toEqual([{ provider: 'claude', flow: 'code' }, { provider: 'codex', flow: 'device' }]);
});

// Mockup app.js:458. Defect: a card that opens the actions (or anything) when tapped, so a scroll
// that starts on it acts.
test('tapping a card does nothing', async () => {
  const world = await launch();
  const before = world.calls.length;
  expect(screen.queryByRole('button', { name: 'Ada' })).not.toBeOnTheScreen();
  await fireEvent.press(screen.getByLabelText('Ada'));
  await presentSheets();
  await settle(world.scheduler);
  expect(screen.queryByRole('button', { name: 'Rename' })).not.toBeOnTheScreen();
  expect(world.calls.slice(before).filter(call => call.method.startsWith('accounts.'))).toEqual([]);
  await openActions(world, 'Ada');
  expect(screen.getByRole('button', { name: 'Rename' })).toBeOnTheScreen();
});

// Owner (2026-11-03): logins stay grouped by provider with no heading, each avatar carries its
// provider, and one Add account offers every way in. Defects: a provider heading left on the page,
// a per-provider add button left beside the one row, or a sheet choice wired to the wrong flow.
test('no provider headings, one Add account, and its sheet routes each choice', async () => {
  const world = await launch();
  expect(screen.queryByRole('header', { name: 'Claude Code' })).not.toBeOnTheScreen();
  expect(screen.queryByRole('header', { name: 'Codex' })).not.toBeOnTheScreen();
  expect(screen.getAllByRole('button', { name: /^Add / }).map(button => button.props.accessibilityLabel)).toEqual(['Add account']);
  expect(within(screen.getByLabelText('Ada')).getByTestId('login-avatar-mark')).toBeOnTheScreen();
  await press(world, 'Add account');
  await press(world, 'OpenCode · API key');
  expect(screen.getByLabelText('API key')).toBeOnTheScreen();
  expect(starts(world)).toEqual([]);
});

// Root D09, mockup app.js:689. Defect: forgetting the login a CLI is signed in with, which leaves
// that CLI without credentials.
test('an active login offers Park, and only a parked one offers Remove', async () => {
  const world = await launch();
  await openActions(world, 'Personal');
  expect(screen.queryByRole('button', { name: 'Remove' })).not.toBeOnTheScreen();
  expect(screen.queryByText('Park it first')).not.toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Park' })).toBeOnTheScreen();
  await act(async () => closeSheet());
  await settle(world.scheduler);
  await openActions(world, 'Ada');
  expect(screen.getByRole('button', { name: 'Remove' })).toBeEnabled();
  await press(world, 'Remove');
  expect(world.called('accounts.forget').map(call => call.params)).toEqual([{ provider: 'claude', accountId: 'parked' }]);
});

// Owner, 2026-10-30. Defects: the raw tier reaches the badge, as "Default_claude_max_20x" did; a
// login with only its week (Anthropic removed Ultra's 5-hour limit) draws an empty or 0% 5-hour row;
// or a real 5-hour window goes missing.
test('the raw tier reads as its plan, and each card draws only the windows its machine serves', async () => {
  await launch();
  const ultra = within(screen.getByLabelText('Personal'));
  expect(ultra.getByText('Ultra')).toBeOnTheScreen();
  expect(ultra.queryByText('5-hour')).not.toBeOnTheScreen();
  expect(ultra.getByLabelText('Weekly 18% used')).toBeOnTheScreen();
  expect(within(screen.getByLabelText('Ada')).getByLabelText('5-hour 42% used')).toBeOnTheScreen();
});

// Owner, 2026-10-30: long press offers Move to, and the sheet picks the harness. Defects: the old
// per-harness rows stay, the login moves before a harness is picked, or the move is sent as an
// activation or without the place it leaves.
test('Move to opens a sheet that picks the harness, then moves the login', async () => {
  const world = await launch();
  await openActions(world, 'Personal');
  expect(screen.queryByRole('button', { name: 'Activate in pi' })).not.toBeOnTheScreen();
  await press(world, 'Move to…');
  expect(screen.getByRole('header', { name: 'Move Personal' })).toBeOnTheScreen();
  expect(screen.getByText('Leaves Claude Code without a login.')).toBeOnTheScreen();
  expect(screen.getByText('2 running chats in Claude Code will stop.')).toBeOnTheScreen();
  expect(world.called('accounts.move')).toEqual([]);
  await press(world, 'Move and stop 2');
  expect(world.called('accounts.move').map(call => call.params)).toEqual([{ provider: 'claude', fromPlaceId: 'default', toPlaceId: '@pi', force: true }]);
  expect(world.called('accounts.activate')).toEqual([]);
});

// Root D22, E12. Defects: running sessions stopped without asking, or the confirmed activation
// sent without `force` so the machine refuses it.
test('activation with running sessions asks first', async () => {
  const world = await launch();
  await openActions(world, 'Ada');
  await press(world, 'Activate in…');
  await press(world, 'Claude Code', 'radio');
  expect(screen.getByText('2 running chats in Claude Code will stop.')).toBeOnTheScreen();
  expect(world.called('accounts.activate')).toEqual([]);
  await press(world, 'Activate and stop 2');
  expect(world.called('accounts.activate').map(call => call.params)).toEqual([{ provider: 'claude', accountId: 'parked', placeId: 'default', force: true, keepRunning: false }]);
  expect(screen.queryByRole('button', { name: 'Keep running' })).not.toBeOnTheScreen();
});

// Backend D271. Defects: a setup token change can't leave the running sessions alone, Keep
// running still stops them, or the token's park asks only to stop them.
test('a setup token change can keep the running sessions', async () => {
  const world = await launch();
  await act(async () => world.source.call('accounts.addToken', { provider: 'claude', token: 'sk-ant-oat01-keep' }, { env: MOCK_MACHINE }));
  await settle(world.scheduler);
  await openActions(world, 'Claude Code token');
  await press(world, 'Activate in…');
  await press(world, 'Keep running', 'radio');
  expect(screen.getByText('2 running chats in Claude Code will keep running on their current login.')).toBeOnTheScreen();
  await press(world, 'Activate');
  expect(world.called('accounts.activate').map(call => call.params)).toEqual([
    { provider: 'claude', accountId: expect.any(String), placeId: 'default', force: false, keepRunning: true },
  ]);
  await openActions(world, 'Claude Code token');
  await press(world, 'Park');
  expect(screen.getByText('Park with 2 running sessions?')).toBeOnTheScreen();
  expect(screen.getByText(SESSIONS_KEEP_TEXT)).toBeOnTheScreen();
  await press(world, 'Stop sessions');
  expect(world.called('accounts.park').map(call => call.params)).toEqual([{ provider: 'claude', placeId: 'default', force: true, keepRunning: false }]);
});

// Root E08. Defect: an expired device code left on screen with no way to get a new one.
test('a Codex device code that expires offers New code', async () => {
  const world = await launch();
  await press(world, 'Add account');
  await press(world, 'Codex · Browser login');
  expect(screen.getByText('Waiting for approval')).toBeOnTheScreen();
  const [progress] = world.started;
  // The machine ends the sign-in when its code expires; the mock has no clock for it, so it is ended here and reported expired.
  await act(async () => { await world.source.call('accounts.signin.cancel', { signinId: progress!.signinId }); });
  await settle(world.scheduler);
  await act(async () => {
    for (const handlers of world.signIns) handlers.event?.({ ...progress!, state: 'expired', reason: 'timeout' }, '99');
  });
  await settle(world.scheduler);
  expect(screen.getByText('This code expired.')).toBeOnTheScreen();
  await press(world, 'New code');
  expect(starts(world)).toEqual([{ provider: 'codex', flow: 'device' }, { provider: 'codex', flow: 'device' }]);
  expect(screen.getByText('Waiting for approval')).toBeOnTheScreen();
  expect(screen.queryByRole('alert')).not.toBeOnTheScreen();
  expect(world.started).toHaveLength(2);
});

test.each(['exchanging', 'adopting'] as const)('Codex stops asking for approval while %s', async state => {
  const world = await launch();
  await press(world, 'Add account');
  await press(world, 'Codex · Browser login');
  await act(async () => {
    for (const handlers of world.signIns) handlers.event?.({ ...world.started[0]!, state }, '99');
  });
  await settle(world.scheduler);
  expect(screen.queryByRole('button', { name: 'Open OpenAI page' })).toBeNull();
  expect(screen.queryByRole('button', { name: 'Copy code' })).toBeNull();
  expect(screen.getByText('Finishing sign-in')).toBeOnTheScreen();
});

test('a failed Codex start offers a new code without waiting for approval', async () => {
  const world = await launch(undefined, true);
  await press(world, 'Add account');
  await press(world, 'Codex · Browser login');
  expect(screen.getByText('Sign-in unavailable')).toBeOnTheScreen();
  expect(screen.queryByText('Waiting for approval')).toBeNull();
  await press(world, 'New code');
  expect(screen.getByText('Waiting for approval')).toBeOnTheScreen();
});

test('Open sign-in page retries a failed start and opens the new URL in one tap', async () => {
  const open = jest.spyOn(Linking, 'openURL').mockResolvedValue(true);
  try {
    const world = await launch(undefined, true);
    await press(world, 'Add account');
    await press(world, 'Claude Code · Browser login');
    expect(screen.getByText('Sign-in unavailable')).toBeOnTheScreen();
    await press(world, 'Open sign-in page');
    expect(world.started).toHaveLength(1);
    expect(open).toHaveBeenCalledWith(world.started[0]!.url);
  } finally { open.mockRestore(); }
});

test('a sign-in the machine saved but could not activate says why, once, for 6 s (20 words at about 200 words a minute), with no way to retry', async () => {
  const world = await launch();
  await press(world, 'Add account');
  await press(world, 'Codex · Browser login');
  const [progress] = world.started;
  const refusal = '1 running session uses this account; stop it first';
  await act(async () => {
    for (const handlers of world.signIns) handlers.event?.({ ...progress!, state: 'succeeded', accountId: 'landed', reason: 'account_in_use', error: refusal }, '99');
  });
  await settle(world.scheduler);
  expect(screen.getAllByText(`Signed in, but not activated: ${refusal}`)).toHaveLength(1);
  expect(screen.queryByText('Waiting for approval')).not.toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'New code' })).not.toBeOnTheScreen();
  expect(screen.queryByText(refusal)).not.toBeOnTheScreen();
  await act(async () => { jest.advanceTimersByTime(1700); });
  expect(screen.getByText(`Signed in, but not activated: ${refusal}`)).toBeOnTheScreen();
  await act(async () => { jest.advanceTimersByTime(4300); });
  expect(screen.queryByText(`Signed in, but not activated: ${refusal}`)).not.toBeOnTheScreen();
});

test('an activated sign-in says only that it signed in, and leaves after 1.7 s', async () => {
  const world = await launch();
  await press(world, 'Add account');
  await press(world, 'Codex · Browser login');
  const [progress] = world.started;
  await act(async () => {
    for (const handlers of world.signIns) handlers.event?.({ ...progress!, state: 'succeeded', accountId: 'landed' }, '99');
  });
  await settle(world.scheduler);
  expect(screen.getByText('Signed in to Codex')).toBeOnTheScreen();
  expect(screen.queryByText(/not activated/)).not.toBeOnTheScreen();
  await act(async () => { jest.advanceTimersByTime(1700); });
  expect(screen.queryByText('Signed in to Codex')).not.toBeOnTheScreen();
});

// The desktop's 8301e74a. Defects: a sign-in the machine no longer has (a restarted daemon answers
// none, or a newer sign-in for the same provider replaced it) keeps waiting for approval forever,
// or keeps taking a code it will refuse; or the moment before the topic shows a new sign-in reads as lost.
test('a sign-in the machine lost ends with a way to start again', async () => {
  const world = await launch();
  await press(world, 'Add account');
  await press(world, 'Codex · Browser login');
  expect(screen.getByText('Waiting for approval')).toBeOnTheScreen();
  await act(async () => { for (const handlers of world.signIns) handlers.snapshot(null, '0'); });
  await settle(world.scheduler);
  expect(screen.getByText('This sign-in ended on the machine.')).toBeOnTheScreen();
  expect(screen.queryByText('Waiting for approval')).not.toBeOnTheScreen();
  // The restarted machine has no such sign-in any more.
  const [first] = world.started;
  await act(async () => { await world.source.call('accounts.signin.cancel', { signinId: first!.signinId }); });
  await press(world, 'New code');
  expect(screen.getByText('Waiting for approval')).toBeOnTheScreen();
  const [, second] = world.started;
  await act(async () => { for (const handlers of world.signIns) handlers.event?.({ ...second!, signinId: 'newer-elsewhere' }, '100'); });
  await settle(world.scheduler);
  expect(screen.getByText('This sign-in ended on the machine.')).toBeOnTheScreen();
});

test('renaming preserves labels changed on the machine while the sheet was open', async () => {
  const world = await launch();
  await openActions(world, 'Personal');
  await press(world, 'Rename');
  await act(async () => {
    await world.source.call('settings.set', { key: 'accounts.labels', value: { 'account:demo': 'Personal', 'account:other': 'Team' } });
  });
  await fireEvent.changeText(screen.getByLabelText('Login name'), 'Private');
  await press(world, 'Save');
  expect(world.called('settings.set').at(-1)?.params).toEqual({ key: 'accounts.labels', value: { 'account:demo': 'Private', 'account:other': 'Team' } });
  expect(screen.getByLabelText('Private')).toBeOnTheScreen();
});

// Desktop parity (rename clears). Defect: a login's name that can't be removed, or an empty name
// saved as the label so the login shows nothing.
test("an empty name clears a login's label and its identity name shows again", async () => {
  const world = await launch();
  await openActions(world, 'Personal');
  await press(world, 'Rename');
  await fireEvent.changeText(screen.getByLabelText('Login name'), '');
  await press(world, 'Save');
  const saved = world.called('settings.set').map(call => call.params as { key: string; value: Record<string, string> }).filter(change => change.key === 'accounts.labels');
  expect(saved.at(-1)?.value).not.toHaveProperty('account:demo');
  expect(within(screen.getByLabelText('Bob')).getByText('bob@example.com')).toBeOnTheScreen();
});

// Root I-D2, E40, D19. Defects: a picker with one machine, or a pick that changes what the page
// shows without changing the route's machine, so an action opened later lands on the old one.
test("the machine picker moves the page to the picked machine's route", async () => {
  const one = await launch();
  expect(screen.queryByRole('button', { name: /^Accounts, machine / })).not.toBeOnTheScreen();
  await act(async () => closeSheet());
  await act(async () => disposeMachineData(MOCK_MACHINE));
  const scheduler = one.scheduler;
  const calls: { method: string; env?: string }[] = [];
  const recorded = (source: ReturnType<typeof createMockHost>) => Object.create(source, {
    call: { value: ((method, params, options) => { calls.push({ method, env: options?.env }); return source.call(method, params, options); }) as HostDataSource['call'] },
  }) as HostDataSource;
  await act(async () => {
    serveMachines({ [MOCK_MACHINE]: recorded(createMockHost({ scenario: 'demo', scheduler })), gateway: recorded(createMockHost({ scenario: 'demo', scheduler, environmentId: 'gateway' })) },
      { [MOCK_MACHINE]: 'Demo', gateway: 'Gateway' });
  });
  await settle(scheduler);
  await act(async () => { navigationRef.navigate('Accounts', { machine: MOCK_MACHINE }); });
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Accounts, machine Demo' }));
  await presentSheets();
  await fireEvent.press(screen.getByRole('radio', { name: 'Gateway' }));
  await settle(scheduler);
  expect(navigationRef.getCurrentRoute()).toMatchObject({ name: 'Accounts', params: { machine: 'gateway' } });
  expect(screen.getByRole('button', { name: 'Accounts, machine Gateway' })).toBeOnTheScreen();
  await openActions({ scheduler }, 'Ada');
  await fireEvent.press(screen.getByRole('button', { name: 'Remove' }));
  await presentSheets();
  await settle(scheduler);
  expect(calls.filter(call => call.method === 'accounts.forget')).toEqual([{ method: 'accounts.forget', env: 'gateway' }]);
  await act(async () => disposeMachineData('gateway'));
});

const MINUTE = 60_000;
const DAY = 24 * 60 * MINUTE;
/**
 * The owner's machine as the desktop showed it: Claude with a model's own weekly limit, and beside
 * the Codex CLI's login one that only pi's slot holds, read from the pool, with two limit resets.
 * The machine serves each login's usage on its `usage` topic.
 */
async function launchOwnerMachine(claudeStatus?: 'ok' | 'reconnect' | 'uncertain', weeklyPercent = 85, claudeFailure?: UsageReport['failure'], claudeReadFor?: string) {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  const now = Date.now();
  // Half a minute of slack, so the minutes the page counts down from stay whole while the test settles.
  const session = now + (3 * 60 + 38) * MINUTE + 30_000;
  const weekly = now + (33 * 60) * MINUTE + 30_000;
  const resets = [now + 16 * DAY, now + 25 * DAY];
  const piSlot: AccountPlace = { id: '@pi', provider: 'codex', path: '/Users/demo/.pi/agent/auth.json', native: false, liveSessions: 0, harness: 'pi', label: 'pi', spawnable: false, login: { accountId: 'pi-login', kind: 'oauth' } };
  const piLogin: AccountView = { id: 'pi-login', provider: 'codex', kind: 'oauth', identityKey: 'codex/pi', identity: { email: 'pi@example.com', plan: 'Pro 5x' }, placeIds: ['@pi'], pooled: true, status: 'ok', createdAt: 0 };
  const served = new Map<string, UsageReport>([
    [usageSourceKey({ kind: 'place', provider: 'claude', placeId: 'default' }), { windows: [
      { kind: 'session', label: '5-hour', usedPercent: 0, windowMinutes: 300, resetsAt: session },
      { kind: 'weekly', label: 'Weekly', usedPercent: weeklyPercent, windowMinutes: 10_080, resetsAt: weekly },
      { kind: 'modelWeekly', model: 'Fable', label: 'Fable weekly', usedPercent: 35, windowMinutes: 10_080, resetsAt: weekly },
    ], resets: [], ...(claudeReadFor ? { identityKey: claudeReadFor } : {}), ...(claudeFailure ? { failure: claudeFailure } : claudeStatus ? { fetchedAt: now - 18 * MINUTE, failure: { reason: 'signInExpired' as const, message: 'Claude refused the current access token (401 token_expired)' } } : {}) }],
    [usageSourceKey({ kind: 'pool', provider: 'codex', accountId: 'pi-login' }), {
      windows: [{ kind: 'weekly', label: 'Weekly', usedPercent: 0, windowMinutes: 10_080, resetsAt: weekly }],
      resets: resets.map((at, index) => ({ id: `reset-${index}`, title: 'Full reset', expiresAt: at })),
    }],
  ]);
  const withPi = (snapshot: AccountsSnapshot): AccountsSnapshot => ({ ...snapshot, places: [...snapshot.places, piSlot], accounts: [...snapshot.accounts, piLogin] });
  const calls: { method: string; params: unknown }[] = [];
  serveDemo(Object.create(source, {
    call: { value: ((method, params, options) => { calls.push({ method, params }); return source.call(method, params, options); }) as HostDataSource['call'] },
    subscribe: { value: ((topic, params, handlers, options) => {
      const report = topic === 'usage' ? served.get(usageSourceKey((params as { source: UsageSource }).source)) : undefined;
      if (report) {
        queueMicrotask(() => (handlers as unknown as SubscriptionHandlers<'usage'>).snapshot({ kind: 'fetch', usage: report }, '1'));
        return { close() {}, restart() {}, input() {} };
      }
      if (topic === 'accounts' && (params as { provider: string }).provider === 'claude' && claudeStatus) {
        const accounts = handlers as unknown as SubscriptionHandlers<'accounts'>;
        const expired = (data: AccountsSnapshot): AccountsSnapshot => ({ ...data, accounts: data.accounts.map(account => account.id === 'demo' ? { ...account, status: claudeStatus, expiresAt: now - MINUTE } : account) });
        return source.subscribe('accounts', { provider: 'claude' }, { ...accounts, snapshot: (data, cursor) => accounts.snapshot(expired(data), cursor), event: (data, cursor) => accounts.event(expired(data), cursor) }, options);
      }
      if (topic !== 'accounts' || (params as { provider: string }).provider !== 'codex') return source.subscribe(topic, params, handlers, options);
      const accounts = handlers as unknown as SubscriptionHandlers<'accounts'>;
      return source.subscribe('accounts', { provider: 'codex' }, { ...accounts, snapshot: (data, cursor) => accounts.snapshot(withPi(data), cursor), event: (data, cursor) => accounts.event(withPi(data), cursor) }, options);
    }) as HostDataSource['subscribe'] },
  }) as HostDataSource);
  await render(<App />);
  await settle(scheduler);
  await act(async () => { navigationRef.navigate('Accounts', { machine: MOCK_MACHINE }); });
  await settle(scheduler);
  return { scheduler, session, weekly, calls };
}

test.each([[69, 'normal'], [69.6, 'warning'], [70, 'warning'], [89, 'warning'], [89.6, 'danger'], [90, 'danger'], [100, 'danger']] as const)('colors each Accounts usage value and bar independently at %s%%', async (percent, tone) => {
  await launchOwnerMachine(undefined, percent);
  const card = within(screen.getByLabelText('Personal'));
  const meter = card.getByLabelText(`Weekly ${Math.round(percent)}% used`);
  const theme = deriveTheme(DEFAULT_APPEARANCE);
  const color = tone === 'danger' ? theme.failed : tone === 'warning' ? theme.needs : theme.text;
  expect(within(meter).getByText(percent === 100 ? 'Full' : `${Math.round(percent)}%`)).toHaveStyle({ color });
  const [, bar] = meter.children as TestInstance[];
  expect(bar!.children[0] as TestInstance).toHaveStyle({ backgroundColor: tone === 'normal' ? theme.done : color });
  expect(card.getByText('0%')).toHaveStyle({ color: theme.text });
});

test.each(['ok', 'reconnect'] as const)('stale usage keeps its age without inventing a logout when account status is %s', async status => {
  const world = await launchOwnerMachine(status);
  const card = within(screen.getByLabelText('Personal'));
  expect(card.getByText('Usage from 18m ago: Claude refused the current access token (401 token_expired).')).toBeOnTheScreen();
  expect(card.getByText(status === 'reconnect' ? 'Sign in again' : 'Token expired')).toBeOnTheScreen();
  await openActions(world, 'Personal');
  if (status === 'reconnect') expect(screen.getByRole('button', { name: 'Sign in again' })).toBeOnTheScreen();
  else expect(screen.queryByRole('button', { name: 'Sign in again' })).not.toBeOnTheScreen();
});

test('an unconfirmed refresh offers sign-in without a move the machine would refuse', async () => {
  const world = await launchOwnerMachine('uncertain');
  expect(within(screen.getByLabelText('Personal')).getByText('Refresh unconfirmed')).toBeOnTheScreen();
  await openActions(world, 'Personal');
  expect(screen.getByRole('button', { name: 'Sign in again' })).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Move to…' })).not.toBeOnTheScreen();
});

test("a paused Claude subscription offers Open billing as the card's button", async () => {
  const open = jest.spyOn(Linking, 'openURL').mockResolvedValue(true);
  try {
    await launchOwnerMachine(undefined, 85, { reason: 'subscriptionPaused', message: 'Claude refused this login, usually because a payment is past due' });
    const card = within(screen.getByLabelText('Personal'));
    expect(card.getByText('Claude refused this login, usually because a payment is past due')).toBeOnTheScreen();
    const billing = card.getByRole('button', { name: 'Open billing' });
    expect(billing).toHaveStyle({ backgroundColor: deriveTheme(DEFAULT_APPEARANCE).fillControl });
    await fireEvent.press(billing);
    expect(open).toHaveBeenCalledWith('https://claude.ai/settings/billing');
  } finally { open.mockRestore(); }
});

test("each card's corner badge shows its provider's company logo, Anthropic for a Claude login and OpenAI for a Codex one", async () => {
  await launchOwnerMachine();
  const paths = (xml: string) => [...xml.matchAll(/ d="([^"]+)"/g)].map(match => match[1]!);
  const badge = (name: string) => JSON.stringify(within(screen.getByLabelText(name)).getByTestId('login-avatar-mark').toJSON());
  for (const [name, company, harness] of [['Personal', COMPANY_MARKS.anthropic, 'claude'], ['pi@example.com', COMPANY_MARKS.openai, 'codex']] as const) {
    for (const d of paths(company)) expect(badge(name)).toContain(d);
    for (const d of paths(providerMark(harness)!)) expect(badge(name)).not.toContain(d);
  }
});

// Desktop parity (owner, 2026-10-13). Defects: a login read from the pool (pi's, or a parked one)
// shows "No usage windows reported" and loses its limit resets; a model's own weekly limit and the
// plan dropped; windows named apart from the machine's; a reset shown without its date.
test("every login shows the machine's windows, plan and resets, a login pi holds included", async () => {
  const world = await launchOwnerMachine();
  expect(screen.queryByText('No usage windows reported')).not.toBeOnTheScreen();
  const bob = within(screen.getByLabelText('Personal'));
  expect(bob.getByText('Ultra')).toBeOnTheScreen();
  expect(bob.getByText('claude')).toBeOnTheScreen();
  for (const meter of ['5-hour 0% used', 'Weekly 85% used', 'Fable weekly 35% used']) expect(bob.getByLabelText(meter)).toBeOnTheScreen();
  expect(bob.getByText(`Resets in 3h 38m at ${resetTime(world.session, Date.now(), '24h')}`)).toBeOnTheScreen();
  const pi = within(screen.getByLabelText('pi@example.com'));
  expect(pi.getByText('Pro 5x')).toBeOnTheScreen();
  expect(pi.getByText('pi')).toBeOnTheScreen();
  expect(pi.getByLabelText('Weekly 0% used')).toBeOnTheScreen();
  expect(pi.getAllByText('Full reset')).toHaveLength(2);
  expect(pi.getAllByText(/^until /)).toHaveLength(2);
  // The parked Claude login shows the usage the mock machine serves for its pool account.
  expect(within(screen.getByLabelText('Ada')).getByLabelText('5-hour 42% used')).toBeOnTheScreen();
});

// Owner (2026-10-30). Defects: "Browser login" stays a badge, the plan leaves the name's line, a "…"
// button left on the card, a window squeezed beside another, a hairline under a window, a reset
// line set apart from the window's name, or a divider on a card with no resets.
test('the plan sits on the name line, each window has its own row with its reset line under the bar, and one divider sits over the resets', async () => {
  const world = await launchOwnerMachine();
  const card = screen.getByLabelText('Personal');
  expect(within(card).getByText('Personal').parent).toBe(within(card).getByText('Ultra').parent);
  expect(within(card).getByText('bob@example.com')).toBeOnTheScreen();
  expect(within(card).queryByText('Browser login')).not.toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: /^Actions for/ })).not.toBeOnTheScreen();
  const meters = ['5-hour 0% used', 'Weekly 85% used', 'Fable weekly 35% used'].map(label => within(card).getByLabelText(label));
  for (const meter of meters) {
    expect(StyleSheet.flatten(meter.props.style).width).toBeUndefined();
    expect(StyleSheet.flatten(meter.parent?.props.style)?.flexDirection).not.toBe('row');
  }
  expect(meters[0]!.parent).toBe(meters[1]!.parent);
  // The name and percent, the bar, then the reset line in the name's type, with nothing between.
  expect(meters[0]!.children).toHaveLength(3);
  const [head, bar, reset] = meters[0]!.children as TestInstance[];
  expect(StyleSheet.flatten(bar!.props.style).height).toBe(4);
  expect(reset!.props.children).toBe(`Resets in 3h 38m at ${resetTime(world.session, Date.now(), '24h')}`);
  const name = StyleSheet.flatten((head!.children[0] as TestInstance).props.style);
  expect(StyleSheet.flatten(reset!.props.style)).toMatchObject({ fontSize: name.fontSize, color: name.color });
  expect(resetLine({ resetsAt: world.weekly }, Date.now(), '24h')).toBe(`Resets in 1d 9h at ${resetTime(world.weekly, Date.now(), '24h')}`);
  expect(resetLine({ resetsAt: null }, Date.now(), '24h')).toBe('Not started');
  // A card's only divider is the one over its resets, as on the desktop.
  const dividers = (node: TestInstance) => node.queryAll(child => {
    const style = StyleSheet.flatten(child.props.style);
    return style?.height === 1 || (style?.borderTopWidth ?? 0) > 0;
  });
  expect(dividers(card)).toEqual([]);
  const pi = screen.getByLabelText('pi@example.com');
  expect(dividers(pi)).toEqual([within(pi).getByLabelText('Limit resets')]);
});

// Owner (2026-10-13). Defect: the login's actions unreachable once the … button went, by touch or
// by VoiceOver.
test("a long press, or VoiceOver's action on the name, opens the login's actions", async () => {
  const world = await launchOwnerMachine();
  await openActions(world, 'Personal');
  expect(screen.getByRole('header', { name: 'Personal' })).toBeOnTheScreen();
  for (const action of ['Park', 'Rename']) expect(screen.getByRole('button', { name: action })).toBeOnTheScreen();
  await act(async () => closeSheet());
  await settle(world.scheduler);
  await fireEvent(within(screen.getByLabelText('Ada')).getByText('Ada'), 'accessibilityAction', { nativeEvent: { actionName: 'menu' } });
  await presentSheets();
  await settle(world.scheduler);
  expect(screen.getByRole('button', { name: 'Remove' })).toBeEnabled();
});

// Root D22, desktop `canUseReset`. Defects: a reset spent with the login's id instead of the Codex
// folder that holds it, which the machine cannot find; or Use reset offered for a login only pi's
// slot holds, whose reset no Codex session can use.
test('Use reset spends through the Codex folder that holds the login', async () => {
  const world = await launchOwnerMachine();
  await openActions(world, 'pi@example.com');
  expect(screen.queryByRole('button', { name: 'Use reset' })).not.toBeOnTheScreen();
  await act(async () => closeSheet());
  await settle(world.scheduler);
  await openActions(world, 'demo@example.com');
  await fireEvent.press(screen.getByRole('button', { name: 'Use reset' }));
  await presentSheets();
  await fireEvent.press(screen.getByRole('button', { name: 'Use reset' }));
  await settle(world.scheduler);
  expect(world.calls.filter(call => call.method === 'usage.codex.consumeResetCredit').map(call => call.params)).toEqual([
    expect.objectContaining({ accountId: 'default', creditId: 'demo-credit', expectedIdentityKey: 'codex/demo' }),
  ]);
  expect(screen.queryByText('That reset is already spent')).not.toBeOnTheScreen();
});

test('Use reset spends a Claude reset through the Claude folder that holds the login, and a held-back one says why', async () => {
  const world = await launch();
  expect(screen.getByText('Usable once you reach a limit it refills')).toBeOnTheScreen();
  await openActions(world, 'Personal');
  await fireEvent.press(screen.getByRole('button', { name: 'Use reset' }));
  await presentSheets();
  expect(screen.getByText(/Claude limits refill now\. This uses the reset that expires/)).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Use reset' }));
  await settle(world.scheduler);
  expect(world.called('usage.codex.consumeResetCredit').map(call => call.params)).toEqual([
    expect.objectContaining({ provider: 'claude', accountId: 'default', creditId: 'claude-grant', expectedIdentityKey: 'bob/work' }),
  ]);
  expect(screen.queryByText('New model launch: one Fable reset')).not.toBeOnTheScreen();
  expect(screen.getByText('Fable reset')).toBeOnTheScreen();
});

test('a Claude reset tried again after a usage read asks the machine anew', async () => {
  const world = await launch('cooldown');
  for (let attempt = 0; attempt < 2; attempt++) {
    await act(async () => { closeSheet(); world.scheduler.advance(5 * 60_000); });
    await settle(world.scheduler);
    await openActions(world, 'Personal');
    await fireEvent.press(screen.getByRole('button', { name: 'Use reset' }));
    await presentSheets();
    await fireEvent.press(screen.getByRole('button', { name: 'Use reset' }));
    await settle(world.scheduler);
  }
  const keys = world.called('usage.codex.consumeResetCredit').map(call => (call.params as { idempotencyKey: string }).idempotencyKey);
  expect(keys).toHaveLength(2);
  expect(new Set(keys).size).toBe(2);
});

// Owner ruling (2026-10-13): the machine reads usage and sends it. Defects: Accounts waits for a
// read of its own on entry, or reads usage itself at all.
test('Accounts shows the usage the machine serves and reads none itself', async () => {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  const world = counted(source);
  serveDemo(world.host);
  await render(<App />);
  await settle(scheduler);
  // The app follows every login's usage from launch, so Accounts opens on it.
  expect(world.subscribes.filter(item => item.topic === 'usage').length).toBeGreaterThan(0);
  const enter = async () => {
    await act(async () => { navigationRef.navigate('Accounts', { machine: MOCK_MACHINE }); });
    await settle(scheduler);
  };
  await enter();
  expect(within(screen.getByLabelText('Personal')).getByLabelText('Weekly 18% used')).toBeOnTheScreen();
  await swipeBack(); await settle(scheduler);
  await enter();
  await act(async () => { scheduler.advance(60 * MINUTE); });
  await settle(scheduler);
  expect(world.called('usage.get')).toEqual([]);
});

// D270. Defects: the folder's own login under an assigned token shows as the login its sessions
// use; it can't take the folder back; its Park or a move to pi parks the token instead; or a token
// can't be read back on the phone.
test("a folder's login behind a token takes the folder back, and the token reads back", async () => {
  const world = await launch();
  const token = await act(async () => world.source.call('accounts.addToken', { provider: 'claude', token: 'sk-ant-oat01-phone' }, { env: MOCK_MACHINE }));
  await act(async () => world.source.call('accounts.activate', { provider: 'claude', accountId: token.id, placeId: 'default', force: true }, { env: MOCK_MACHINE }));
  await settle(world.scheduler);
  expect(within(screen.getByLabelText('Personal')).getByText('claude · behind token')).toBeOnTheScreen();

  await openActions(world, 'Personal');
  expect(screen.queryByRole('button', { name: 'Park' })).not.toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Activate in pi' })).not.toBeOnTheScreen();
  await press(world, 'Use in claude');
  expect(world.called('accounts.activate').map(call => call.params)).toContainEqual({ provider: 'claude', accountId: 'demo', placeId: 'default', force: false, keepRunning: false });
  expect(within(screen.getByLabelText('Personal')).queryByText('claude · behind token')).not.toBeOnTheScreen();

  await openActions(world, 'Claude Code token');
  await press(world, 'Show setup token');
  expect(screen.getByLabelText('Setup token').props.value).toBe('sk-ant-oat01-phone');
  expect(screen.getByRole('button', { name: 'Copy' })).toBeEnabled();
});

test("a read that names another known login is not drawn on this login's card", async () => {
  await launchOwnerMachine(undefined, 85, undefined, 'ada/personal');
  const card = within(screen.getByLabelText('Personal'));
  expect(card.queryByText('Weekly')).not.toBeOnTheScreen();
  expect(card.getByText('Reading usage…')).toBeOnTheScreen();
});

test('an unused window draws an empty bar', async () => {
  await launchOwnerMachine();
  const meter = within(screen.getByLabelText('Personal')).getByLabelText('5-hour 0% used');
  const [, bar] = meter.children as TestInstance[];
  expect(bar!.children[0] as TestInstance).toHaveStyle({ width: '0%' });
});

test("the reset countdown moves on each minute while Accounts stays open", async () => {
  await launchOwnerMachine();
  const card = within(screen.getByLabelText('Personal'));
  expect(card.getByText(/^Resets in 3h 38m at /)).toBeOnTheScreen();
  await act(async () => { jest.advanceTimersByTime(60_000); });
  expect(card.getByText(/^Resets in 3h 37m at /)).toBeOnTheScreen();
});

test('a sign-in state the phone does not know keeps waiting', async () => {
  const world = await launch();
  await press(world, 'Add account');
  await press(world, 'Codex · Browser login');
  const [progress] = world.started;
  await act(async () => { for (const handlers of world.signIns) handlers.event?.({ ...progress!, state: 'unknown' }, '99'); });
  await settle(world.scheduler);
  expect(screen.getByText('Waiting for approval')).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'New code' })).not.toBeOnTheScreen();
});

test('a Park the machine refuses for a chat started since the page read it asks to stop it, then parks', async () => {
  const world = await launch();
  const call = world.source.call.bind(world.source);
  let refused = false;
  jest.spyOn(world.source, 'call').mockImplementation(((method, params, options) => {
    if (method !== 'accounts.park' || refused) return call(method, params, options);
    refused = true;
    return Promise.reject(new HostError('A chat runs on this login', { wire: { code: 'busy', reason: 'account_in_use', message: 'A chat runs on this login', uncertain: false, retryable: false } }));
  }) as HostDataSource['call']);
  await openActions(world, 'demo@example.com');
  await press(world, 'Park');
  expect(screen.getByText('Stop 1 running session?')).toBeOnTheScreen();
  await press(world, 'Park');
  expect(world.called('accounts.park').map(entry => entry.params)).toEqual([
    { provider: 'codex', placeId: 'default', force: false, keepRunning: false },
    { provider: 'codex', placeId: 'default', force: true, keepRunning: false },
  ]);
});
