import { act, fireEvent, render, within } from '@testing-library/react-native';
import { settleSheets } from '@minicode/modals/testing';
import { createMockHost, createManualScheduler } from '@minicode/host/mock';
import { accountPreviewFixtures } from '@minicode/minibot/demo';
import { accountAction, accountStoreWriter, readAccounts, readSignIns } from '@minicode/core';
import type { MachineAccess } from '@minicode/client';
import type { SubscriptionHandlers } from '@minicode/host';
import type { ResetOutcome } from '@minicode/protocol';
import { createLiveRuntime } from '../app/source';
import { LiveApp } from './LiveApp';
import { liveNavigation } from './tapRouting';
import { Meter } from './Accounts';
import { colors } from '../theme/tokens';
import { Linking } from 'react-native';
import * as Localization from 'expo-localization';

async function fixture(resetOutcome?: ResetOutcome, accountState?: string, snapshot = machineSnapshot) {
  const preview = accountState ? accountPreviewFixtures(accountState) : undefined;
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: 'agents', environmentId: 'a', scheduler, app: 'minibot', clientKind: 'mobile', accounts: preview?.accounts });
  scheduler.advance(0);
  if (preview) await host.call('settings.set', { key: 'accounts.labels', value: preview.labels });
  await host.call('minibot.home.ensure', { harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised' });
  await host.call('minibot.profile.update', { onboarded: true });
  const signIns: SubscriptionHandlers<'accounts.signin'>[] = [];
  const machines: MachineAccess = { status: () => host.status, subscribeStatus: (_env, fn) => host.onStatus(fn), subscribe: (topic, params, handlers, env, options) => {
    if (topic === 'accounts.signin') signIns.push(handlers as SubscriptionHandlers<'accounts.signin'>);
    return host.subscribe(topic, params, handlers, { ...options, env });
  } };
  const actual = host.call.bind(host), calls = jest.spyOn(host, 'call');
  if (resetOutcome) calls.mockImplementation(((method, params, options) => method === 'usage.codex.consumeResetCredit' ? Promise.resolve(resetOutcome) : actual(method, params, options)) as typeof host.call);
  const runtime = createLiveRuntime({ host, machines, preference: { read: async () => null, write: async () => {} },
    machineList: { getSnapshot: () => snapshot, subscribe: () => () => {} },
    pair: async () => {}, retryPairing: async () => {}, reconnect() {}, disconnect: async () => {}, dispose() {},
    cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} },
  });
  const view = await render(<LiveApp runtime={runtime} />);
  async function flush() { await act(async () => { scheduler.advance(0); await Promise.resolve(); scheduler.advance(0); }); }
  await flush(); await flush();
  await fireEvent.press(view.getByRole('button', { name: 'Settings' })); await navigationSettled();
  await fireEvent.press(view.getByRole('button', { name: 'Accounts' })); await navigationSettled(); await flush(); await flush();
  if (accountState === 'accounts-assigned-token') await act(async () => {
    accountStoreWriter('a').setUsage({ kind: 'place', provider: 'claude', placeId: 'default' }, { identityKey: 'synthetic-token', windows: [], resets: [], failure: { reason: 'notReported', message: 'Claude usage is unavailable for this account' } });
  });
  const sent = (method: string) => calls.mock.calls.filter(([name]) => name === method).map(([, params, options]) => ({ env: options?.env, params }));
  return { view, flush, sent, host, signIns, scheduler, calls, actual };
}
type Fixture = Awaited<ReturnType<typeof fixture>>;
// Owner, 2026-10-30: a long press opens every action, as on Minicode, and usage stays on the page. Defects: a button stays on a card, or a sheet loses its primary action.
test('a login card has no buttons, a long press opens its actions, and Forget waits there while it is active', async () => {
  const f = await fixture();
  try {
    expect(f.view.getAllByLabelText('Personal')).toHaveLength(1);
    // Owner, 2026-10-30: one header and one state wording. Defects: a running count or parked date comes back, or "Browser login" stays visible.
    expect(card(f, 'Personal').getByText('claude')).toBeOnTheScreen();
    expect(card(f, 'Personal').getByText('bob@example.com')).toBeOnTheScreen();
    expect(card(f, 'Personal').queryByText(/\d running/)).toBeNull();
    // Anthropic removed Ultra's 5-hour limit. Defect: a login with only its week draws an empty or 0% 5-hour row; a real one still shows.
    expect(card(f, 'Personal').getByText('Ultra')).toBeOnTheScreen();
    expect(card(f, 'Personal').queryByText('5-hour')).toBeNull();
    expect(card(f, 'Personal').getByText('Weekly')).toBeOnTheScreen();
    expect(card(f, 'Ada').getByText('5-hour')).toBeOnTheScreen();
    expect(card(f, 'Ada').getByText('Parked')).toBeOnTheScreen();
    expect(card(f, 'Personal').queryByText('Browser login')).toBeNull();
    // An active login offers Park rather than a dim Forget.
    expect(card(f, 'Personal').queryAllByRole('button')).toEqual([]);
    expect(card(f, 'Ada').queryAllByRole('button')).toEqual([]);
    expect(f.view.queryByRole('button', { name: 'Park' })).toBeNull();
    await longPress(f, 'Personal');
    expect(f.view.getByRole('button', { name: 'Move to…' })).toBeOnTheScreen();
    expect(f.view.getByRole('button', { name: 'Park' })).toBeOnTheScreen();
    expect(f.view.queryByRole('button', { name: 'Forget' })).toBeNull();
    expect(f.view.queryByText('Park it first')).toBeNull();
    expect(f.view.getByRole('button', { name: 'Rename' })).toBeOnTheScreen();
  } finally { await f.view.unmount(); }
});
const machineSnapshot = { machines: [{ environmentId: 'a', name: 'Synthetic Mac', baseUrl: 'https://a.test', state: 'paired' as const, history: [] }], unsaved: false };
beforeEach(() => { jest.useFakeTimers(); jest.clearAllMocks(); });
afterEach(() => { jest.useRealTimers(); jest.restoreAllMocks(); });
async function navigationSettled() { await act(async () => jest.advanceTimersByTime(1000)); }
async function sheetOpened() { await act(async () => jest.advanceTimersByTime(40)); await act(async () => settleSheets()); }
async function press(f: Fixture, name: string | RegExp) { await fireEvent.press(f.view.getByRole('button', { name })); await sheetOpened(); await f.flush(); }
const card = (f: Fixture, name: string) => within(f.view.getByLabelText(name));
async function longPress(f: Fixture, name: string) { await fireEvent(f.view.getByLabelText(name), 'longPress'); await sheetOpened(); await f.flush(); }

// Owner, 2026-10-30: switcher, the selected provider's Auto-rotate, its accounts, Add account. Defects: the row sits above the switcher, or follows another provider.
test('one provider at a time: a card per login, and the selected provider\'s Auto-rotate row between the switcher and its cards', async () => {
  const f = await fixture();
  const labels: string[] = [];
  type Node = string | { props: { accessibilityLabel?: string }; children: Node[] | null };
  const walk = (node: Node) => {
    if (typeof node === 'string') labels.push(node);
    else { if (node.props.accessibilityLabel) labels.push(node.props.accessibilityLabel); node.children?.forEach(walk); }
  };
  walk(f.view.toJSON() as Node);
  const order = ['OpenCode', 'Claude auto-rotate', 'Personal', 'Add account'].map(label => labels.indexOf(label));
  expect(order).not.toContain(-1);
  expect(order).toEqual([...order].sort((a, b) => a - b));
  expect(f.view.getByRole('button', { name: 'Claude auto-rotate' })).toBeOnTheScreen();
  expect(f.view.queryByRole('button', { name: 'Codex auto-rotate' })).toBeNull();
  // Owner, 2026-10-30: the switch and the login choices live in the sheet. Defect: they stay inline on the page.
  expect(f.view.queryByRole('switch', { name: 'Auto-rotate Claude' })).toBeNull();
  expect(card(f, 'Ada').getByText(/^Parked/)).toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('tab', { name: 'Codex' })); await f.flush();
  expect(f.view.getByLabelText('demo@example.com')).toBeOnTheScreen();
  expect(f.view.queryByRole('button', { name: 'Claude auto-rotate' })).toBeNull();
  expect(f.view.queryByRole('button', { name: 'Codex auto-rotate' })).toBeNull();
  await f.view.unmount();
});

let localeChanges = 0;
function changeDeviceLocale(locale: string) {
  const { DateTimeFormat } = Intl, { now } = Date, later = ++localeChanges * 60_000;
  jest.spyOn(Intl, 'DateTimeFormat').mockImplementation((locales, options) => new DateTimeFormat(locales ?? locale, options));
  jest.spyOn(Date, 'now').mockImplementation(() => now() + later);
}

test('usage meters show the dated footer and reset accessibility label', async () => {
  changeDeviceLocale('en-GB');
  const now = new Date(2026, 0, 7, 12).getTime();
  const view = await render(<Meter now={now} window={{ kind: 'weekly', label: 'Weekly', usedPercent: 5, windowMinutes: 10_080, resetsAt: new Date(2026, 0, 14, 9).getTime() }} />);
  expect(view.getByText('6d 21h · 14 Jan, 09:00')).toBeOnTheScreen();
  expect(view.getByLabelText('Weekly, 5% used, Resets 14 Jan, 09:00')).toBeOnTheScreen();
  expect(view.queryByText(/Runs out|Lasts to the reset|Out until/)).toBeNull();
  await view.unmount();
});

test.each([
  [true, 'en-US', 'Resets Jan 14, 09:00'],
  [false, 'en-GB', 'Resets 14 Jan, 9:00 am'],
] as const)("usage meters follow the phone's 24-Hour Time setting (%s), not the %s locale's clock", async (uses24hourClock, locale, resets) => {
  changeDeviceLocale(locale);
  jest.spyOn(Localization, 'useCalendars').mockReturnValue([{ uses24hourClock } as Localization.Calendar]);
  const now = new Date(2026, 0, 7, 12).getTime();
  const view = await render(<Meter now={now} window={{ kind: 'weekly', label: 'Weekly', usedPercent: 5, windowMinutes: 10_080, resetsAt: new Date(2026, 0, 14, 9).getTime() }} />);
  expect(view.getByLabelText(`Weekly, 5% used, ${resets}`)).toBeOnTheScreen();
  await view.unmount();
});

test.each([
  [5, colors.ink],
  [69.4, colors.ink],
  [69.5, colors.tone2],
  [89.4, colors.tone2],
  [89.5, colors.attn],
  [100, colors.attn],
] as const)('usage meters color %s%% by usage, not early-window pace', async (usedPercent, color) => {
  const now = new Date(2026, 0, 7, 12).getTime();
  const view = await render(<Meter now={now} window={{ kind: 'weekly', label: 'Weekly', usedPercent, windowMinutes: 10_080, resetsAt: now + 165 * 3_600_000 }} />);
  expect(view.getByText(usedPercent >= 100 ? 'Full' : `${Math.round(usedPercent)}%`)).toHaveStyle({ color });
  expect(view.queryByText(/Runs out|Lasts to the reset|Out until/)).toBeNull();
  await view.unmount();
});

test('a card shows every dated window on the page', async () => {
  const DateTimeFormat = Intl.DateTimeFormat;
  jest.spyOn(Intl, 'DateTimeFormat').mockImplementation((locales, options) => new DateTimeFormat(locales ?? 'en-GB', options));
  const now = new Date(2026, 0, 7, 12).getTime();
  jest.setSystemTime(now);
  const f = await fixture();
  try {
    await act(async () => accountStoreWriter('a').setUsage({ kind: 'place', provider: 'claude', placeId: 'default' }, {
      identityKey: 'synthetic-meter', resets: [], windows: [
        { kind: 'session', label: '5-hour', usedPercent: 75, windowMinutes: 300, resetsAt: now + 3 * 3_600_000 },
        { kind: 'weekly', label: 'Weekly', usedPercent: 5, windowMinutes: 10_080, resetsAt: now + 165 * 3_600_000 },
      ],
    }));
    const personal = card(f, 'Personal');
    expect(personal.getByText('75%')).toHaveStyle({ color: colors.tone2 });
    expect(personal.getByLabelText('Weekly, 5% used, Resets 14 Jan, 09:00')).toBeOnTheScreen();
    expect(personal.getByText('2h 59m · 7 Jan, 15:00')).toBeOnTheScreen();
    expect(personal.getByText('6d 20h · 14 Jan, 09:00')).toBeOnTheScreen();
    expect(f.view.queryByText(/Runs out|Lasts to the reset|Out until/)).toBeNull();
  } finally { await f.view.unmount(); }
});

test.each([[99.4, '99%'], [99.5, 'Full'], [100, 'Full'], [120, 'Full']] as const)('a %s%% meter shows %s and keeps its numeric usage value', async (usedPercent, text) => {
  const now = new Date(2026, 0, 7, 12).getTime();
  const view = await render(<Meter now={now} window={{ kind: 'weekly', label: 'Weekly', usedPercent, windowMinutes: 10_080, resetsAt: now + 165 * 3_600_000 }} />);
  expect(view.getByText(text)).toBeOnTheScreen();
  expect(view.getByLabelText(new RegExp(`^Weekly, ${Math.round(Math.min(usedPercent, 100))}% used,`))).toBeOnTheScreen();
  await view.unmount();
});

test('full windows say Full on the login card', async () => {
  const f = await fixture();
  try {
    await act(async () => accountStoreWriter('a').setUsage({ kind: 'place', provider: 'claude', placeId: 'default' }, {
      identityKey: 'synthetic-full', resets: [], windows: [
        { kind: 'session', label: '5-hour', usedPercent: 100, windowMinutes: 300, resetsAt: Date.now() + 3 * 3_600_000 },
        { kind: 'weekly', label: 'Weekly', usedPercent: 100, windowMinutes: 10_080, resetsAt: Date.now() + 165 * 3_600_000 },
      ],
    }));
    expect(card(f, 'Personal').getAllByText('Full')).toHaveLength(2);
  } finally { await f.view.unmount(); }
});

test('a blocked login shows its reason and its one action; a stale read shows a dated warning instead of bars', async () => {
  const f = await fixture(), open = jest.spyOn(Linking, 'openURL').mockResolvedValue(true);
  const place = { kind: 'place', provider: 'claude', placeId: 'default' } as const, message = 'Subscription paused until its unpaid invoice is paid';
  try {
    await act(async () => accountStoreWriter('a').setUsage(place, { identityKey: 'synthetic-blocked', resets: [], windows: [], failure: { reason: 'subscriptionPaused', message } }));
    expect(card(f, 'Personal').getByText(message)).toBeOnTheScreen();
    await fireEvent.press(card(f, 'Personal').getByRole('button', { name: 'Open billing' }));
    expect(open).toHaveBeenCalledWith(accountAction('claude', 'subscriptionPaused')!.url);
    await act(async () => accountStoreWriter('a').setUsage(place, { identityKey: 'synthetic-blocked', resets: [], fetchedAt: Date.now() - 6 * 3_600_000,
      windows: [{ kind: 'session', label: '5-hour', usedPercent: 40, windowMinutes: 300, resetsAt: Date.now() + 3_600_000 }], failure: { reason: 'readFailed', message: 'Claude did not answer' } }));
    expect(card(f, 'Personal').getByText(/^Usage could not be read since .+: Claude did not answer\.$/)).toBeOnTheScreen();
    expect(card(f, 'Personal').queryByLabelText(/% used/)).toBeNull();
    expect(card(f, 'Personal').queryByText(message)).toBeNull();
  } finally { open.mockRestore(); await f.view.unmount(); }
});

// Defect: the rotation switch or a login choice writes the wrong field.
test('the rotation sheet turns auto-rotate on and takes a login out', async () => {
  const f = await fixture();
  await press(f, 'Claude auto-rotate');
  await fireEvent.press(f.view.getByRole('switch', { name: 'Auto-rotate Claude' })); await f.flush(); await f.flush();
  expect(f.view.getByRole('checkbox', { name: 'Include Ada' })).toBeChecked();
  await fireEvent.press(f.view.getByRole('checkbox', { name: 'Include Ada' })); await f.flush(); await f.flush();
  expect(f.view.getByRole('checkbox', { name: 'Include Ada' })).not.toBeChecked();
  expect(f.sent('accounts.rotation.set')).toEqual([
    { env: 'a', params: { kind: 'provider', provider: 'claude', enabled: true } },
    { env: 'a', params: { kind: 'account', provider: 'claude', accountId: 'parked', included: false } },
  ]);
  await f.view.unmount();
});

// Defects: Activate where sessions run skips the question, or the confirmed call doesn't stop them.
test('a parked card\'s Activate, first in its sheet, picks the place and asks before stopping running sessions', async () => {
  const f = await fixture();
  await longPress(f, 'Ada');
  await press(f, 'Activate');
  await fireEvent.press(f.view.getByRole('radio', { name: /^Claude Code/ })); await sheetOpened(); await f.flush();
  expect(f.view.getByText('Personal will be parked.')).toBeOnTheScreen();
  await press(f, 'Activate and stop 2');
  expect(f.sent('accounts.activate')).toEqual([{ env: 'a', params: { provider: 'claude', accountId: 'parked', placeId: 'default', force: true, keepRunning: false } }]);
  await f.view.unmount();
});

// Defects: Park or Forget skip their confirmation, or name the wrong place or login.
test('Park and Forget confirm, then send the place and the login', async () => {
  const f = await fixture();
  await fireEvent.press(f.view.getByRole('tab', { name: 'Codex' })); await f.flush();
  await longPress(f, 'demo@example.com');
  await press(f, 'Park');
  await press(f, 'Park');
  expect(f.sent('accounts.park')).toEqual([{ env: 'a', params: { provider: 'codex', placeId: 'default', force: false, keepRunning: false } }]);
  await fireEvent.press(f.view.getByRole('tab', { name: 'Claude' })); await f.flush();
  await longPress(f, 'Ada');
  await press(f, 'Forget');
  await press(f, 'Forget');
  expect(f.sent('accounts.forget')).toEqual([{ env: 'a', params: { provider: 'claude', accountId: 'parked' } }]);
  await f.view.unmount();
});

test.each([
  ['unknown', 'Unknown Codex reset outcome; check usage before starting a new operation.'],
  ['noCredit', 'No banked resets are available.'],
  ['alreadyRedeemed', 'That reset is already spent.'],
] as const)('shows the %s reset outcome instead of discarding it', async (outcome, text) => {
  const f = await fixture(outcome);
  try {
    await fireEvent.press(f.view.getByRole('tab', { name: 'Codex' })); await f.flush();
    await longPress(f, 'demo@example.com'); await press(f, 'Use a full reset'); await press(f, 'Use reset');
    expect(f.view.getByText(text)).toBeOnTheScreen();
    if (outcome === 'unknown') expect(f.view.getByRole('alert')).toHaveTextContent(/Unknown Codex reset outcome/);
    else {
      expect(f.view.queryByRole('alert')).toBeNull();
      await longPress(f, 'demo@example.com'); await press(f, 'Dismiss');
      expect(f.view.queryByText(text)).toBeNull();
    }
  } finally { await f.view.unmount(); }
});

// Defects: the phone asks for a browser sign-in its browser can't receive, or a pasted token keeps its line breaks.
test('Add account signs Claude in with a code to paste and takes an OpenCode key', async () => {
  const f = await fixture();
  await press(f, 'Add account');
  await press(f, 'Sign in with Claude');
  expect(f.sent('accounts.signin.start')).toEqual([{ env: 'a', params: { provider: 'claude', flow: 'code' } }]);
  await press(f, 'Back');
  await fireEvent.press(f.view.getByRole('radio', { name: 'OpenCode' }));
  await press(f, 'Paste an API key');
  await fireEvent.changeText(f.view.getByLabelText('API key'), 'sk-go-ab\ncd');
  await press(f, 'Add');
  expect(f.sent('accounts.addToken')).toEqual([{ env: 'a', params: { provider: 'opencode', token: 'sk-go-abcd' } }]);
  await f.view.unmount();
});

test('a sign-in the machine saved but could not activate says why once, for 6 s (20 words at about 200 words a minute), and the sheet closes', async () => {
  const f = await fixture();
  await press(f, 'Add account');
  await fireEvent.press(f.view.getByRole('radio', { name: 'Codex' }));
  await press(f, 'Use a device code');
  const started = readSignIns('a').codex!;
  const refusal = '1 running session uses this account; stop it first';
  await act(async () => { for (const handlers of f.signIns) handlers.event?.({ ...started, state: 'succeeded', accountId: 'landed', reason: 'account_in_use', error: refusal }, '99'); });
  await sheetOpened(); await f.flush();
  expect(f.view.getAllByText(`Signed in, but not activated: ${refusal}`)).toHaveLength(1);
  expect(f.view.queryByText('Waiting for approval')).toBeNull();
  expect(f.view.queryByRole('alert')).toBeNull();
  await act(async () => { jest.advanceTimersByTime(1700); });
  expect(f.view.getByText(`Signed in, but not activated: ${refusal}`)).toBeOnTheScreen();
  await act(async () => { jest.advanceTimersByTime(4300); });
  expect(f.view.queryByText(`Signed in, but not activated: ${refusal}`)).toBeNull();
  await f.view.unmount();
});

test('an activated sign-in shows no not-activated message', async () => {
  const f = await fixture();
  await press(f, 'Add account');
  await fireEvent.press(f.view.getByRole('radio', { name: 'Codex' }));
  await press(f, 'Use a device code');
  const started = readSignIns('a').codex!;
  await act(async () => { for (const handlers of f.signIns) handlers.event?.({ ...started, state: 'succeeded', accountId: 'landed' }, '99'); });
  await sheetOpened(); await f.flush();
  expect(f.view.queryByText(/not activated/)).toBeNull();
  expect(f.view.queryByText('Waiting for approval')).toBeNull();
  await f.view.unmount();
});

test('an expired device code stops waiting and can be replaced in the same sheet', async () => {
  const f = await fixture();
  try {
    await press(f, 'Add account');
    await fireEvent.press(f.view.getByRole('radio', { name: 'Codex' }));
    await press(f, 'Use a device code');
    const started = readSignIns('a').codex!;
    await act(async () => { await f.host.call('accounts.signin.cancel', { signinId: started.signinId }); });
    await f.flush();
    await act(async () => { for (const handlers of f.signIns) handlers.event?.({ ...started, state: 'expired' }, '99'); });
    expect(f.view.queryByText('Waiting for approval')).toBeNull();
    expect(f.view.queryByText(started.userCode!)).toBeNull();
    await press(f, 'New code');
    expect(f.sent('accounts.signin.start')).toHaveLength(2);
    expect(f.view.getByText('Waiting for approval')).toBeOnTheScreen();
  } finally { await f.view.unmount(); }
});

test('a browser failure leaves the sign-in page available without displaying its URL', async () => {
  const open = jest.spyOn(Linking, 'openURL').mockRejectedValueOnce(new Error('Cannot open private-sign-in-url')).mockResolvedValue(true);
  const f = await fixture();
  try {
    await press(f, 'Add account'); await press(f, 'Sign in with Claude');
    await press(f, 'Open the sign-in page');
    expect(f.view.getByRole('alert')).toHaveTextContent('Couldn’t open the sign-in page.');
    expect(f.view.queryByText(/private-sign-in-url/)).toBeNull();
    await press(f, 'Open the sign-in page');
    expect(f.view.queryByRole('alert')).toBeNull();
    expect(open).toHaveBeenCalledTimes(2);
    expect(f.sent('accounts.signin.start')).toHaveLength(1);
  } finally { await f.view.unmount(); }
});

test('Open starts a fresh Claude code flow after a rejected code and opens the new URL', async () => {
  const open = jest.spyOn(Linking, 'openURL').mockResolvedValue(undefined), f = await fixture();
  try {
    await press(f, 'Add account'); await press(f, 'Sign in with Claude');
    await press(f, 'Open the sign-in page');
    const oldUrl = open.mock.calls[0][0];
    await fireEvent.changeText(f.view.getByLabelText('Code from the sign-in page'), 'rejected#synthetic');
    await press(f, 'Sign in');
    expect(f.view.getByRole('alert')).toHaveTextContent(/rejected/);
    await press(f, 'Open the sign-in page');
    expect(f.sent('accounts.signin.start')).toHaveLength(2);
    expect(open.mock.calls[1][0]).not.toBe(oldUrl);
    expect(f.view.getByLabelText('Code from the sign-in page').props.value).toBe('');
  } finally { await f.view.unmount(); }
});

test('Rename and Replace API key use the pinned protocol params', async () => {
  const f = await fixture();
  try {
    await longPress(f, 'Personal'); await press(f, 'Rename');
    await fireEvent.changeText(f.view.getByLabelText('Name'), 'Private'); await press(f, 'Save');
    expect(f.sent('settings.set')).toEqual([{ env: 'a', params: { key: 'accounts.labels', value: { 'account:demo': 'Private' } } }]);
    await fireEvent.press(f.view.getByRole('tab', { name: 'OpenCode' })); await f.flush();
    await longPress(f, 'OpenCode Go'); await press(f, 'Replace API key');
    await fireEvent.changeText(f.view.getByLabelText('API key'), 'sk-go-synthetic replacement'); await press(f, 'Replace');
    expect(f.sent('accounts.replaceToken')).toEqual([{ env: 'a', params: { provider: 'opencode', accountId: 'opencode-demo', token: 'sk-go-syntheticreplacement' } }]);
  } finally { await f.view.unmount(); }
});

test.each([false, true])('A setup token can be parked with keepRunning=%s, revealed, then forgotten', async keepRunning => {
  const f = await fixture(undefined, 'accounts-assigned-token');
  try {
    expect(card(f, 'Personal').getByText('claude · behind token')).toBeOnTheScreen();
    expect(card(f, 'Studio').getByText('Claude usage is unavailable for this account')).toBeOnTheScreen();
    expect(card(f, 'Studio').queryByRole('button', { name: 'Move' })).toBeNull();
    await longPress(f, 'Studio');
    expect(f.view.queryByRole('button', { name: 'Forget' })).toBeNull();
    await press(f, 'Park');
    expect(f.view.getByText('Claude Code returns to its own login.')).toBeOnTheScreen();
    if (keepRunning) await press(f, 'Keep running');
    await press(f, keepRunning ? 'Park' : 'Park and stop 1');
    expect(f.sent('accounts.park')).toEqual([{ env: 'a', params: { provider: 'claude', placeId: 'default', force: !keepRunning, keepRunning } }]);
    await longPress(f, 'Studio'); await press(f, 'Show setup token'); await press(f, 'Show');
    expect(f.view.getByText('sk-ant-oat01-mock-studio-token')).toBeOnTheScreen();
    await press(f, 'Close');
    await longPress(f, 'Studio'); await press(f, 'Forget'); await press(f, 'Forget');
    expect(f.sent('accounts.forget')).toEqual([{ env: 'a', params: { provider: 'claude', accountId: 'studio-token' } }]);
    expect(f.view.queryByLabelText('Studio')).toBeNull();
  } finally { await f.view.unmount(); }
});

test.each([false, true])('Use in Claude Code takes the folder back with keepRunning=%s and no other destination', async keepRunning => {
  const f = await fixture(undefined, 'accounts-assigned-token');
  try {
    await longPress(f, 'Personal'); await press(f, 'Use in Claude Code');
    expect(f.sent('accounts.activate')).toEqual([]);
    expect(f.view.getByText('Activate Personal in Claude Code?')).toBeOnTheScreen();
    expect(f.view.queryAllByRole('radio')).toHaveLength(0);
    expect(f.view.getByText(/Kept running, they stay on the login they started with/)).toBeOnTheScreen();
    await press(f, keepRunning ? 'Keep running' : 'Stop sessions');
    expect(f.sent('accounts.activate')).toEqual([{ env: 'a', params: { provider: 'claude', accountId: 'demo', placeId: 'default', force: !keepRunning, keepRunning } }]);
    expect(card(f, 'Personal').queryByText(/behind token/)).toBeNull();
    expect(card(f, 'Studio').getByText(/^Parked/)).toBeOnTheScreen();
  } finally { await f.view.unmount(); }
});

test('L4: Rename merges labels saved after opening the dialog', async () => {
  const f = await fixture();
  try {
    await longPress(f, 'Personal'); await press(f, 'Rename');
    await f.host.call('settings.set', { key: 'accounts.labels', value: { 'account:demo': 'Personal', 'account:parked': 'Concurrent label' } }, { env: 'a' });
    await fireEvent.changeText(f.view.getByLabelText('Name'), 'Private'); await press(f, 'Save');
    expect(f.sent('settings.set').at(-1)).toEqual({ env: 'a', params: { key: 'accounts.labels', value: { 'account:demo': 'Private', 'account:parked': 'Concurrent label' } } });
  } finally { await f.view.unmount(); }
});

test('L4: Rename can remove its label and return to the provider identity', async () => {
  const f = await fixture();
  try {
    await longPress(f, 'Personal'); await press(f, 'Rename');
    await fireEvent.changeText(f.view.getByLabelText('Name'), '');
    expect(f.view.getByRole('button', { name: 'Save' })).not.toBeDisabled();
    await press(f, 'Save');
    expect(f.sent('settings.set').at(-1)).toEqual({ env: 'a', params: { key: 'accounts.labels', value: {} } });
  } finally { await f.view.unmount(); }
});

// Owner, 2026-10-30: the plan reads as its own badge under the name. Defect: the raw tier id or a stale pill reaches the card.
test('the plan badge reads the tier on the name line', async () => {
  const f = await fixture();
  try {
    await act(async () => {
      const entry = readAccounts('a').claude!;
      accountStoreWriter('a').setAccounts('claude', { ...entry, snapshot: { ...entry.snapshot!, accounts: entry.snapshot!.accounts.map(login => login.id === 'demo' ? { ...login, identity: { ...login.identity, plan: 'Default_claude_max_20x' } } : login) } });
    });
    expect(card(f, 'Personal').getByText('Ultra')).toBeOnTheScreen();
  } finally { await f.view.unmount(); }
});

test('a Claude login uses its reset through its folder like a Codex one', async () => {
  const f = await fixture();
  try {
    await longPress(f, 'Personal'); await press(f, 'Use a reset');
    expect(f.view.getByText(/Claude limits refill now\. This uses the reset that expires/)).toBeOnTheScreen();
    await press(f, 'Use reset');
    expect(f.sent('usage.codex.consumeResetCredit')).toEqual([{ env: 'a', params: expect.objectContaining({ provider: 'claude', accountId: 'default', creditId: 'claude-grant', expectedIdentityKey: 'bob/work' }) }]);
    await longPress(f, 'Personal');
    expect(f.view.getByText('Usable once you reach a limit it refills')).toBeOnTheScreen();
  } finally { await f.view.unmount(); }
});

test.each([
  ['cooldown', 'Another reset on this account is still going through. Nothing was used; try again in a minute.'],
  ['paused', 'This reset is paused. Nothing was used.'],
] as const)('shows the Claude %s refusal on the card', async (outcome, text) => {
  const f = await fixture(outcome);
  try {
    await longPress(f, 'Personal'); await press(f, 'Use a reset'); await press(f, 'Use reset');
    expect(f.view.getByText(text)).toBeOnTheScreen();
  } finally { await f.view.unmount(); }
});

// Defect: Try again from the sheet clears the failure without running it again, or Dismiss runs it.
test('a failed action keeps its text on the card, and its sheet offers Try again and Dismiss', async () => {
  const f = await fixture('unknown');
  try {
    await fireEvent.press(f.view.getByRole('tab', { name: 'Codex' })); await f.flush();
    await longPress(f, 'demo@example.com'); await press(f, 'Use a full reset'); await press(f, 'Use reset');
    expect(card(f, 'demo@example.com').getByRole('alert')).toHaveTextContent(/Unknown Codex reset outcome/);
    expect(card(f, 'demo@example.com').queryAllByRole('button')).toEqual([]);
    await longPress(f, 'demo@example.com'); await press(f, 'Try again'); await press(f, 'Use reset');
    expect(f.sent('usage.codex.consumeResetCredit')).toHaveLength(2);
    await longPress(f, 'demo@example.com'); await press(f, 'Dismiss');
    expect(card(f, 'demo@example.com').queryByRole('alert')).toBeNull();
    expect(f.sent('usage.codex.consumeResetCredit')).toHaveLength(2);
  } finally { await f.view.unmount(); }
});

test('L5: a login card and its actions sheet disable mutations when the machine goes offline', async () => {
  const f = await fixture();
  try {
    await longPress(f, 'Personal');
    await act(async () => f.host.simulateReconnect());
    expect(f.view.getByRole('button', { name: 'Rename' })).toBeDisabled();
    expect(f.view.getByRole('button', { name: 'Move to…' })).toBeDisabled();
  } finally { await f.view.unmount(); }
});

test.each([false, true])('a restarted Google sign-in opens only its own delayed URL unless backed out (%s)', async back => {
  const f = await fixture(), open = jest.spyOn(Linking, 'openURL').mockResolvedValue(true);
  try {
    await press(f, 'Add account');
    await fireEvent.press(f.view.getByRole('radio', { name: 'Google' }));
    await press(f, 'Sign in with Google');
    const first = readSignIns('a').antigravity!;
    await act(async () => { await f.host.call('accounts.signin.cancel', { signinId: first.signinId }); });
    await f.flush();
    await press(f, 'Open the sign-in page');
    expect(f.sent('accounts.signin.start')).toHaveLength(2);
    expect(open).not.toHaveBeenCalled();
    if (back) await press(f, 'Back');
    await act(async () => { f.scheduler.advance(100); }); await f.flush();
    if (back) expect(open).not.toHaveBeenCalled();
    else {
      expect(open).toHaveBeenCalledTimes(1);
      expect(open).toHaveBeenCalledWith(readSignIns('a').antigravity?.url);
    }
  } finally { await f.view.unmount(); }
});

test('the Google tab shows standard OAuth cards with Gemini windows and no machine login or Sign out', async () => {
  const f = await fixture();
  try {
    expect(f.view.queryByLabelText('Antigravity')).toBeNull();
    expect(f.view.queryByText('Signed in on this machine')).toBeNull();
    await fireEvent.press(f.view.getByRole('tab', { name: 'Google' })); await f.flush();
    const googleCard = card(f, 'Alex Chen');
    expect(googleCard.getByText('alex@example.com')).toBeOnTheScreen();
    expect(googleCard.getByText('Pro')).toBeOnTheScreen();
    expect(googleCard.getByLabelText(/^5-hour, 64% used, Resets /)).toBeOnTheScreen();
    expect(googleCard.getByLabelText(/^Weekly, 21% used, Resets /)).toBeOnTheScreen();
    expect(f.view.queryByRole('button', { name: 'Use machine login' })).toBeNull();
    expect(f.view.queryByRole('button', { name: 'Sign out' })).toBeNull();
    await press(f, 'Add account');
    await fireEvent.press(f.view.getByRole('radio', { name: 'Google' })); await f.flush();
    await press(f, 'Sign in with Google');
    expect(f.sent('accounts.signin.start')).toEqual([{ env: 'a', params: { provider: 'antigravity', flow: 'code' } }]);
    await act(async () => { f.scheduler.advance(100); }); await f.flush();
    expect(f.view.getByRole('button', { name: 'Open the sign-in page' })).toBeOnTheScreen();
    await fireEvent.changeText(f.view.getByLabelText('Code from the sign-in page'), '4/0synthetic-code');
    await fireEvent.press(f.view.getAllByRole('button', { name: 'Sign in' }).at(-1)!); await f.flush();
    await act(async () => { f.scheduler.advance(300); }); await sheetOpened(); await f.flush(); await f.flush();
    expect(f.sent('accounts.signin.code')).toEqual([{ env: 'a', params: { signinId: expect.any(String), code: '4/0synthetic-code' } }]);
    expect(card(f, 'Google User').getByText('signed-in@example.com')).toBeOnTheScreen();
    expect(f.view.queryByRole('button', { name: 'Use machine login' })).toBeNull();
    expect(f.view.queryByLabelText('Antigravity')).toBeNull();
  } finally { await f.view.unmount(); }
});

test('a chat sign-in route selects the requested provider on the requested machine', async () => {
  const f = await fixture();
  try {
    await act(async () => liveNavigation.goBack()); await navigationSettled();
    await act(async () => liveNavigation.navigate('Accounts', { environmentId: 'a', provider: 'antigravity' }));
    await navigationSettled(); await f.flush();
    expect(f.view.getByRole('tab', { name: 'Google', selected: true })).toBeOnTheScreen();
  } finally { await f.view.unmount(); }
});

test('machines with the same name can be selected independently for refresh', async () => {
  const first = machineSnapshot.machines[0]!;
  const f = await fixture(undefined, undefined, { ...machineSnapshot, machines: [first, { ...first, environmentId: 'b', baseUrl: 'https://b.test' }] });
  try {
    await press(f, /Machine: Synthetic Mac/);
    await fireEvent.press(f.view.getByRole('radio', { name: 'Synthetic Mac · b' }));
    await sheetOpened(); await f.flush();
    await press(f, 'Refresh logins and usage');
    expect(f.sent('accounts.keepAlive').map(call => call.env)).toEqual(['b', 'b', 'b', 'b']);
  } finally { await f.view.unmount(); }
});

test('refresh stays busy through a partial failure and belongs to the selected machine', async () => {
  const first = machineSnapshot.machines[0]!;
  const f = await fixture(undefined, undefined, { ...machineSnapshot, machines: [first, { ...first, environmentId: 'b', name: 'Laptop' }] });
  let finish!: () => void;
  const slow = new Promise<void>(resolve => { finish = resolve; });
  try {
    f.calls.mockImplementationOnce(async () => { throw new Error('First machine failed'); })
      .mockImplementationOnce(async () => { await slow; throw new Error('Late failure'); });
    await press(f, 'Refresh logins and usage');
    expect(f.view.getByRole('button', { name: 'Refresh logins and usage' })).toBeDisabled();
    await press(f, 'Machine: Synthetic Mac');
    await fireEvent.press(f.view.getByRole('radio', { name: 'Laptop' }));
    await sheetOpened(); await f.flush();
    expect(f.view.getByRole('button', { name: 'Machine: Laptop' })).toBeOnTheScreen();
    expect(f.view.getByRole('button', { name: 'Refresh logins and usage' })).toBeEnabled();
    await act(async () => finish()); await f.flush();
    expect(f.view.queryByText(/First machine failed|Late failure/)).toBeNull();
  } finally { finish(); await f.view.unmount(); }
});

test('refresh shows the returned login when no account event follows', async () => {
  const f = await fixture();
  try {
    const snapshot = readAccounts('a').claude!.snapshot!;
    f.calls.mockResolvedValueOnce({ ...snapshot, accounts: snapshot.accounts.map(login => login.id === 'demo' ? { ...login, status: 'uncertain' as const } : login) });
    await press(f, 'Refresh logins and usage');
    expect(card(f, 'Personal').getByText('Refresh unconfirmed')).toBeOnTheScreen();
    await longPress(f, 'Personal');
    expect(f.view.getByRole('button', { name: 'Sign in again' })).toBeOnTheScreen();
    expect(f.view.queryByRole('button', { name: 'Move to…' })).toBeNull();
  } finally { await f.view.unmount(); }
});

test('Refresh reads Google place usage through the standard account pool', async () => {
  const f = await fixture();
  try {
    await fireEvent.press(f.view.getByRole('button', { name: 'Refresh logins and usage' })); await f.flush();
    const sources = f.sent('usage.get').map(call => (call.params as { source: { kind: string; provider?: string; placeId?: string } }).source);
    expect(sources).toContainEqual({ kind: 'place', provider: 'antigravity', placeId: 'default' });
    expect(sources.some(source => source.kind === 'antigravity')).toBe(false);
  } finally { await f.view.unmount(); }
});

test.each([[42.6, '43%'], [0.3, '1%'], [0, '0%']] as const)('a %s%% meter fills %s of its bar', async (usedPercent, width) => {
  const now = new Date(2026, 0, 7, 12).getTime();
  const view = await render(<Meter now={now} window={{ kind: 'weekly', label: 'Weekly', usedPercent, windowMinutes: 10_080, resetsAt: now + 3_600_000 }} />);
  const [, bar] = view.getByLabelText(/^Weekly, /).children as unknown as { children: unknown[] }[];
  expect(bar!.children[0]).toHaveStyle({ width });
  await view.unmount();
});

test('Refresh reads OpenCode Go once however many keys the pool holds', async () => {
  const f = await fixture();
  try {
    await act(async () => { await f.actual('accounts.addToken', { provider: 'opencode', token: 'synthetic-second-key' }, { env: 'a' }); });
    await f.flush();
    await fireEvent.press(f.view.getByRole('button', { name: 'Refresh logins and usage' })); await f.flush();
    const sources = f.sent('usage.get').map(call => JSON.stringify((call.params as { source: unknown }).source));
    expect(sources.filter(source => source === JSON.stringify({ kind: 'opencodeGo' }))).toHaveLength(1);
    expect(new Set(sources).size).toBe(sources.length);
  } finally { await f.view.unmount(); }
});

test('a sign-in the machine lost ends the code sheet with a way to start again', async () => {
  const f = await fixture();
  try {
    await press(f, 'Add account'); await press(f, 'Sign in with Claude');
    await act(async () => { f.scheduler.advance(0); }); await f.flush();
    await act(async () => { for (const handlers of f.signIns) handlers.snapshot(null, '0'); }); await f.flush();
    expect(f.view.getByRole('alert')).toHaveTextContent('This sign-in ended on the machine.');
    expect(f.view.getByRole('button', { name: 'Open the sign-in page' })).toBeOnTheScreen();
  } finally { await f.view.unmount(); }
});
