import { act, fireEvent, render, within } from '@testing-library/react-native';
import { StyleSheet } from 'react-native';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { HostStatus, SubscriptionHandlers } from '@minicode/host';
import { CONNECTING_SHOWN_AFTER_MS, CONNECTING_SHOWN_FOR_MS, RECONNECT_GRACE_MS, createConnectionGrace, type ConnectionGrace } from '@minicode/core';
import type { BackendStatus, HostSession, MachineStorage, MinibotProfile, SessionSync } from '@minicode/protocol';
import { createLiveRuntime, type MachineList } from '../app/source';
import { LiveApp } from './LiveApp';
import { liveNavigation } from './tapRouting';
import type { LiveRoutes } from './runtime';
import { colors, shadows } from '../theme/tokens';

const ref = { environmentId: 'a', sessionId: 'home' };
const SYNTHETIC = { environmentId: 'a', name: 'Synthetic', baseUrl: 'https://a.test', state: 'paired' as const, history: [] };
const SPARE = { environmentId: 'b', name: 'Spare', baseUrl: 'https://b.test', state: 'paired' as const, history: [] };
const profile: MinibotProfile = { name: 'Mini', shape: 'squircle', color: '#3EF0B1', tone: 'warm', onboarded: true, updatedAt: 1, home: { sessionId: ref.sessionId, projectId: 'project', cwd: '/synthetic' } };
const kept: HostSession = { app: 'minibot', projectId: 'project', createdAt: 1, updatedAt: 2, revision: 2, status: 'idle', session: {
  id: ref.sessionId, cwd: '/synthetic', title: 'Mini', harness: 'claude', model: 'claude:sonnet-5', modelSettings: {}, runtimeMode: 'supervised', busy: false,
  blocks: [{ id: 'u1', role: 'user', text: 'Kept question', turn: { runId: 'r1', state: 'settled' } }, { id: 'a1', role: 'assistant', text: 'Kept answer' }],
} };
const OPEN = { kind: 'open', welcome: {} } as unknown as HostStatus;
const DROPPED: HostStatus = { kind: 'reconnecting', attempt: 1, lastError: { reason: 'socket', message: 'Connection lost' }, nextRetryAt: null };
const graces: ConnectionGrace[] = [];
afterEach(() => { for (const grace of graces.splice(0)) grace.stop(); jest.useRealTimers(); });

function world(initial: HostStatus, { keep = false, savedAt, spare = false, home = true, disk }: { keep?: boolean; savedAt?: number; spare?: boolean; home?: boolean; disk?: MachineStorage } = {}) {
  const machines: MachineList = { machines: spare ? [SYNTHETIC, SPARE] : [SYNTHETIC], unsaved: false };
  const statuses = new Map<string, HostStatus>(machines.machines.map(machine => [machine.environmentId, initial]));
  let sessionEnd: SubscriptionHandlers<'session'>['end'] | undefined, sessionSnapshot: ((sync: SessionSync, cursor: string) => void) | undefined, sessionFeeds = 0;
  const statusListeners = new Set<() => void>(), changed = new Set<() => void>(), reconnect = jest.fn();
  jest.useFakeTimers();
  const machineGraces = new Map(machines.machines.map(machine => {
    const grace = createConnectionGrace(initial, { network: true, onChange: () => { for (const fn of changed) fn(); } });
    grace.start(); graces.push(grace);
    return [machine.environmentId, grace] as const;
  }));
  const runtime = createLiveRuntime({ host: createMockHost({ scenario: 'empty', scheduler: createManualScheduler() }), preference: { read: async () => ref.environmentId, write: async () => {} },
    cache: { read: target => keep && target.sessionId === ref.sessionId ? { value: kept, cursor: 'kept', ...(savedAt === undefined ? {} : { savedAt }) } : undefined, keep() {}, forget() {}, forgetMachine() {} },
    machines: { status: environmentId => statuses.get(environmentId) ?? initial, subscribeStatus: (environmentId, fn) => { const listener = () => fn(statuses.get(environmentId) ?? initial); statusListeners.add(listener); return () => { statusListeners.delete(listener); }; }, subscribe: (topic, _params, handlers) => {
      if (topic === 'minibot.profile') queueMicrotask(() => home ? (handlers.snapshot as (value: MinibotProfile, cursor: string) => void)(profile, '1') : (handlers.end as (reason: string) => void)('environment_offline'));
      if (topic === 'session') { sessionEnd = handlers.end; sessionSnapshot = handlers.snapshot as typeof sessionSnapshot; sessionFeeds++; }
      if (topic === 'backend.status' && disk) queueMicrotask(() => (handlers.snapshot as (value: BackendStatus, cursor: string) => void)({ state: 'running', bootId: 'boot-a', startedAt: 1, running: { total: 0 }, updateReserved: false, storage: disk }, '1'));
      return { close() {}, restart() {}, input() {} };
    } },
    connection: environmentId => machineGraces.get(environmentId)?.connection,
    machineList: { getSnapshot: () => machines, subscribe: fn => { changed.add(fn); return () => { changed.delete(fn); }; } },
    pair: async () => {}, retryPairing: async () => {}, reconnect, disconnect: async () => {}, dispose() {},
  });
  return {
    runtime, reconnect,
    get sessionFeeds() { return sessionFeeds; },
    async set(next: HostStatus, environmentId = 'a') { await act(async () => { statuses.set(environmentId, next); machineGraces.get(environmentId)!.update(next); for (const listener of [...statusListeners]) listener(); for (const fn of [...changed]) fn(); }); },
    async end(reason: string) { await act(async () => { sessionEnd!(reason as never, undefined); }); },
    async answer() { await act(async () => { sessionSnapshot!({ kind: 'snapshot', value: kept }, 'live'); }); },
  };
}
async function launch(w: ReturnType<typeof world>) {
  const view = await render(<LiveApp runtime={w.runtime} />);
  await act(async () => { await jest.advanceTimersByTimeAsync(10); });
  return view;
}
type Rendered = string | { children?: Rendered[] | null } | Rendered[] | null;
const texts = (node: Rendered): string[] => node === null ? [] : typeof node === 'string' ? [node] : Array.isArray(node) ? node.flatMap(texts) : texts(node.children ?? null);
const wait = (ms: number) => act(async () => { await jest.advanceTimersByTimeAsync(ms); });
type Styled = { props: { style?: unknown }; children?: readonly (Styled | string)[] };
const dotOf = (node: Styled): { backgroundColor?: unknown } => {
  const style = StyleSheet.flatten(node.props.style as never) as { width?: number; backgroundColor?: unknown } | undefined;
  if (style?.width === 6) return style;
  for (const child of node.children ?? []) if (typeof child !== 'string') { const found = dotOf(child); if (found !== NONE) return found; }
  return NONE;
};
const NONE = {};

const PAGES: [string, () => void][] = [
  ['Settings', () => liveNavigation.navigate('Settings')],
  ['Machines', () => liveNavigation.navigate('Machines')],
  ['a sub-agent run', () => liveNavigation.navigate('SubagentRun', { environmentId: 'a', sessionId: 'home', runId: 'builtin:call' } satisfies LiveRoutes['SubagentRun'])],
];

test.each(PAGES)('%s: a slow reconnect is the corner chip; past the grace the offline island floats under the band with Retry', async (_page, open) => {
  const w = world(OPEN), view = await launch(w);
  await act(async () => { open(); });
  await w.set(DROPPED);
  await wait(CONNECTING_SHOWN_AFTER_MS - 1);
  expect(view.queryByTestId('connection-chip')).not.toBeOnTheScreen();
  await wait(1);
  expect(view.getByTestId('connection-chip')).toHaveAccessibleName('Reconnecting to Synthetic');
  expect(view.getByTestId('connection-chip')).toHaveTextContent('Reconnecting…');
  expect(view.getByTestId('connection-chip')).toHaveStyle({ height: 32, borderRadius: 16, backgroundColor: colors.tone2, ...shadows.float });
  expect(within(view.getByTestId('connection-chip')).getByText('Reconnecting…')).toHaveStyle({ color: colors.attnInk, fontSize: 13 });
  const circle = within(view.getByTestId('connection-chip')).getByTestId('island-mark');
  expect(circle).toHaveStyle({ width: 26, height: 26, borderRadius: 13, alignItems: 'center', justifyContent: 'center' });
  expect(within(circle).getByTestId('spinner')).toHaveStyle({ width: 13, height: 13, alignItems: 'center', justifyContent: 'center' });
  expect(StyleSheet.flatten(view.getByTestId('connection-corner').props.style)).toMatchObject({ position: 'absolute', top: 106, left: 14 });
  expect(view.queryByText('Synthetic is offline')).not.toBeOnTheScreen();
  await wait(RECONNECT_GRACE_MS - CONNECTING_SHOWN_AFTER_MS);
  expect(view.queryByTestId('connection-chip')).not.toBeOnTheScreen();
  expect(view.getByText('Synthetic is offline')).toBeOnTheScreen();
  await fireEvent.press(view.getByRole('button', { name: 'Retry' }));
  expect(w.reconnect).toHaveBeenCalledWith('a');
  await w.set(OPEN);
  expect(view.queryByText('Synthetic is offline')).not.toBeOnTheScreen();
  await view.unmount();
});

test.each(PAGES)('%s: a machine that unpaired this phone is an island with Pair again, never a chip', async (_page, open) => {
  const w = world(OPEN), view = await launch(w);
  await act(async () => { open(); });
  await w.set({ kind: 'failed', reason: 'unpaired', message: 'Unpaired' });
  expect(view.getByText('Synthetic needs pairing')).toBeOnTheScreen();
  expect(view.getByRole('button', { name: 'Pair again' })).toBeOnTheScreen();
  expect(view.queryByTestId('connection-chip')).not.toBeOnTheScreen();
  await view.unmount();
});

test('the offline island floats over a conversation that scrolls, without moving its feed', async () => {
  const w = world(OPEN, { keep: true }), view = await launch(w);
  const list = view.getByTestId('live-transcript'), padding = () => StyleSheet.flatten(view.getByTestId('live-transcript').props.contentContainerStyle).paddingTop;
  await fireEvent(list, 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 390, height: 700 } } });
  await fireEvent(list, 'contentSizeChange', 390, 2_000);
  const before = padding();
  await w.set(DROPPED);
  await wait(RECONNECT_GRACE_MS);
  expect(view.getByText('Synthetic is offline')).toBeOnTheScreen();
  expect(padding()).toBe(before);
  await view.unmount();
});

test('a conversation shorter than the screen makes room for the island so its first message stays readable', async () => {
  const w = world(OPEN, { keep: true }), view = await launch(w);
  const list = view.getByTestId('live-transcript'), padding = () => StyleSheet.flatten(view.getByTestId('live-transcript').props.contentContainerStyle).paddingTop;
  await fireEvent(list, 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 390, height: 700 } } });
  await fireEvent(list, 'contentSizeChange', 390, 300);
  const before = padding();
  await w.set(DROPPED);
  await wait(RECONNECT_GRACE_MS);
  expect(padding()).toBe(before + 64);
  await view.unmount();
});

test('Home: nothing says Connecting… for the first 2 s of a dial, then one corner chip and the line under Mini, never a centred pill', async () => {
  const w = world({ kind: 'connecting' }), view = await launch(w);
  await wait(CONNECTING_SHOWN_AFTER_MS - 11);
  expect(view.queryByText('Connecting…')).not.toBeOnTheScreen();
  expect(view.queryByTestId('connection-chip')).not.toBeOnTheScreen();
  await wait(1);
  expect(within(view.getByTestId('home-chat-header')).getByText('Connecting…')).toBeOnTheScreen();
  expect(view.getAllByTestId('connection-chip')).toHaveLength(1);
  expect(view.getByTestId('connection-chip')).toHaveTextContent('Connecting…');
  expect(StyleSheet.flatten(view.getByTestId('connection-corner').props.style)).toMatchObject({ top: 112, left: 10 });
  await view.unmount();
});

test('a home session still loading on a machine past its grace shows the offline island, whose Retry redials it', async () => {
  const w = world(DROPPED), view = await launch(w);
  expect(view.getByRole('progressbar', { name: 'Loading Mini' })).toBeOnTheScreen();
  await wait(RECONNECT_GRACE_MS);
  expect(view.getByText('Synthetic is offline')).toBeOnTheScreen();
  await fireEvent.press(view.getByRole('button', { name: 'Retry' }));
  expect(w.reconnect).toHaveBeenCalledWith('a');
  await view.unmount();
});

test('Home with no conversation on an offline machine says so once, in the island, and keeps Open Machines', async () => {
  const w = world(DROPPED, { home: false }), view = await launch(w);
  await wait(RECONNECT_GRACE_MS);
  expect(view.getAllByText('Synthetic is offline')).toHaveLength(1);
  expect(view.getByRole('button', { name: 'Retry' })).toBeOnTheScreen();
  expect(view.getByRole('button', { name: 'Open Machines' })).toBeOnTheScreen();
  await view.unmount();
});

test('the line under Mini keeps its status through a blip and while a message can be queued, and says Read only once the machine needs the user', async () => {
  const w = world(OPEN, { keep: true }), view = await launch(w);
  await w.answer();
  const header = () => within(view.getByTestId('home-chat-header'));
  await w.set(DROPPED);
  await wait(RECONNECT_GRACE_MS - 1);
  expect(header().queryByText('Read only')).not.toBeOnTheScreen();
  await wait(1);
  expect(header().queryByText('Read only')).not.toBeOnTheScreen();
  await w.set({ kind: 'failed', reason: 'unpaired', message: 'Unpaired' });
  expect(header().getByText('Read only')).toBeOnTheScreen();
  await view.unmount();
});

test('Machines: a machine reconnecting beside one past its grace is one island naming both, with no chip over it', async () => {
  const w = world(OPEN, { spare: true }), view = await launch(w);
  await act(async () => { liveNavigation.navigate('Machines'); });
  await w.set(DROPPED, 'b');
  await wait(RECONNECT_GRACE_MS);
  await w.set(DROPPED, 'a');
  await wait(CONNECTING_SHOWN_AFTER_MS);
  expect(view.getByText('2 machines aren’t connected')).toBeOnTheScreen();
  expect(view.queryByTestId('connection-chip')).not.toBeOnTheScreen();
  await view.unmount();
});

test('Machines: a machine not yet heard from in this run has no state word or online dot during the quiet 2 s, then reads Connecting…', async () => {
  const w = world({ kind: 'connecting' }), view = await launch(w);
  await act(async () => { liveNavigation.navigate('Machines'); });
  const row = () => view.getByRole('button', { name: 'Open Synthetic' });
  expect(row().props.accessibilityValue?.text).toBeUndefined();
  expect(within(row()).queryByText(/Online|Connecting/)).not.toBeOnTheScreen();
  expect(dotOf(row()).backgroundColor).not.toBe(colors.accent);
  await wait(CONNECTING_SHOWN_AFTER_MS);
  expect(row()).toHaveAccessibilityValue({ text: 'Connecting…' });
  await view.unmount();
});

test('a kept copy still resyncing after 2 s shows Resyncing…, kept 2 s once the feed answers, and never Up to date', async () => {
  const w = world(OPEN, { keep: true }), view = await launch(w);
  await wait(CONNECTING_SHOWN_AFTER_MS - 20);
  expect(view.queryByTestId('connection-chip')).not.toBeOnTheScreen();
  await wait(20);
  expect(view.getByTestId('connection-chip')).toHaveAccessibleName('Resyncing conversation');
  expect(view.getByTestId('connection-chip')).toHaveTextContent('Resyncing…');
  expect(view.getByTestId('connection-chip')).toHaveStyle({ backgroundColor: colors.accent });
  await w.answer();
  await wait(CONNECTING_SHOWN_FOR_MS - 1);
  expect(view.getByTestId('connection-chip')).toHaveAccessibleName('Resyncing conversation');
  await wait(1);
  expect(view.queryByTestId('connection-chip')).not.toBeOnTheScreen();
  expect(view.queryByText('Up to date')).not.toBeOnTheScreen();
  await view.unmount();
});

test('a resync starting again soon after the last one ended still waits its own 2 s before saying so', async () => {
  const w = world(OPEN, { keep: true }), view = await launch(w);
  await wait(CONNECTING_SHOWN_AFTER_MS);
  await w.answer();
  await wait(CONNECTING_SHOWN_FOR_MS);
  await w.end('internal');
  await fireEvent.press(view.getByRole('button', { name: 'Retry' }));
  expect(view.queryByTestId('connection-chip')).not.toBeOnTheScreen();
  await wait(CONNECTING_SHOWN_AFTER_MS);
  expect(view.getByTestId('connection-chip')).toHaveAccessibleName('Resyncing conversation');
  await view.unmount();
});

test('a saved copy on a connected machine is the island Saved copy after 2 s, whose Retry asks the feed again', async () => {
  const w = world(OPEN, { keep: true, savedAt: Date.now() - 60_000 }), view = await launch(w);
  expect(view.queryByText('Saved copy')).not.toBeOnTheScreen();
  await wait(CONNECTING_SHOWN_AFTER_MS);
  expect(view.getByText('Saved copy')).toBeOnTheScreen();
  const feeds = w.sessionFeeds;
  await fireEvent.press(view.getByRole('button', { name: 'Retry' }));
  expect(w.sessionFeeds).toBe(feeds + 1);
  await view.unmount();
});

test('a kept copy waiting for its reconnecting machine shows no failure once the machine answers', async () => {
  const w = world(DROPPED, { keep: true }), view = await launch(w);
  expect(view.getByText('Kept answer')).toBeOnTheScreen();
  await w.set(OPEN);
  await wait(RECONNECT_GRACE_MS);
  expect(view.queryByText(/is offline/)).not.toBeOnTheScreen();
  expect(view.queryByText('Conversation unavailable')).not.toBeOnTheScreen();
  expect(view.queryByRole('button', { name: 'Retry' })).not.toBeOnTheScreen();
  await view.unmount();
});

test('a conversation failure is a card at the end of the feed, with Retry only where it can help', async () => {
  const w = world(OPEN, { keep: true }), view = await launch(w);
  await w.end('forbidden');
  const card = view.getByTestId('session-unavailable');
  expect(card).toHaveTextContent(/Conversation unavailable/);
  expect(card).toHaveTextContent(/This device can’t open it\. Pair this device with Synthetic again to restore access\./);
  expect(view.queryByRole('button', { name: 'Retry' })).not.toBeOnTheScreen();
  const shown = texts(view.toJSON());
  expect(shown.indexOf('Kept answer')).toBeLessThan(shown.indexOf('Conversation unavailable'));
  expect(within(view.getByTestId('live-transcript')).getByTestId('session-unavailable')).toBeOnTheScreen();
  await w.end('internal');
  const feeds = w.sessionFeeds;
  await fireEvent.press(view.getByRole('button', { name: 'Retry' }));
  expect(w.sessionFeeds).toBe(feeds + 1);
  expect(view.queryByTestId('session-unavailable')).not.toBeOnTheScreen();
  await view.unmount();
});

const GIB = 1024 ** 3;
const diskAt = (level: MachineStorage['level'], availableBytes: number): MachineStorage => ({ level, availableBytes, totalBytes: 926 * GIB, lowBytes: 25 * GIB, criticalBytes: 2 * GIB });

test.each(PAGES)('%s: a full disk on the machine is an island naming the free space, the limit and the ask, with no dismiss', async (_page, open) => {
  const w = world(OPEN, { disk: diskAt('critical', Math.round(1.4 * GIB)) }), view = await launch(w);
  await act(async () => { open(); });
  await wait(10);
  expect(view.getByText('Disk full on Synthetic')).toBeOnTheScreen();
  expect(view.getByText('1.4 GB free of 926 GB. New worktrees and automation runs are paused below 2 GB. Free space to continue.')).toBeOnTheScreen();
  expect(view.queryByRole('button', { name: 'Dismiss' })).not.toBeOnTheScreen();
  await view.unmount();
});

test('a low disk island closes on Dismiss and a machine with room shows none', async () => {
  const w = world(OPEN, { disk: diskAt('low', 18 * GIB) }), view = await launch(w);
  await act(async () => { liveNavigation.navigate('Settings'); });
  await wait(10);
  expect(view.getByText('Disk almost full on Synthetic')).toBeOnTheScreen();
  await fireEvent.press(view.getByRole('button', { name: 'Dismiss' }));
  expect(view.queryByText('Disk almost full on Synthetic')).not.toBeOnTheScreen();
  await view.unmount();
  const roomy = world(OPEN, { disk: diskAt('ok', 300 * GIB) }), shown = await launch(roomy);
  await act(async () => { liveNavigation.navigate('Settings'); });
  await wait(10);
  expect(shown.queryByText(/^Disk (almost )?full on/)).not.toBeOnTheScreen();
  await shown.unmount();
});
