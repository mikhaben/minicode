import { act, fireEvent, render, within } from '@testing-library/react-native';
import { Platform, StyleSheet } from 'react-native';
import { settleSheets } from '@minicode/modals/testing';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { createRouter } from '@minicode/host/router';
import type { HostStatus } from '@minicode/host';
import type { MachineAccess } from '@minicode/client';
import { createLiveRuntime } from '../app/source';
import { LiveApp } from './LiveApp';

type Host = ReturnType<typeof createMockHost>;
const paired = (environmentId: string, name: string) => ({ environmentId, name, baseUrl: `https://${environmentId}.test`, state: 'paired' as const, history: [] });
const UNREACHABLE: HostStatus = { kind: 'failed', reason: 'unreachable', message: 'Synthetic machine unreachable' };

async function fixture({ offline = false }: { offline?: boolean } = {}) {
  const scheduler = createManualScheduler();
  const a = createMockHost({ scenario: 'empty', environmentId: 'a', scheduler, app: 'minibot', clientKind: 'mobile' });
  const b = createMockHost({ scenario: 'empty', environmentId: 'b', scheduler, app: 'minibot', clientKind: 'mobile' });
  scheduler.advance(0);
  const homes = new Map<Host, { projectId: string }>();
  for (const host of [a, b]) {
    homes.set(host, await host.call('minibot.home.ensure', { harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised' }));
    await host.call('minibot.profile.update', { onboarded: true });
  }
  const router = createRouter({ peerOffline: 'queue' });
  router.addPeer('a', a);
  if (!offline) router.addPeer('b', b);
  const hosts: Record<string, Host> = { a, b };
  const machines: MachineAccess = {
    status: id => offline && id === 'b' ? UNREACHABLE : hosts[id]!.status,
    subscribeStatus: (id, fn) => offline && id === 'b' ? () => {} : hosts[id]!.onStatus(fn),
    subscribe: (topic, params, handlers, env, options) => router.subscribe(topic, params, handlers, { ...options, env }),
  };
  const calls = jest.spyOn(router, 'call');
  const machineList = { machines: [paired('a', 'Synthetic Mac'), paired('b', 'Second Mac')], unsaved: false };
  const runtime = createLiveRuntime({ host: router, machines, preference: { read: async () => 'a', write: async () => {} }, machineList: { getSnapshot: () => machineList, subscribe: () => () => {} },
    pair: async () => {}, retryPairing: async () => {}, reconnect() {}, disconnect: async () => {}, dispose() { router.removePeer('a'); router.removePeer('b'); },
    cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} } });
  async function flush() { await act(async () => { scheduler.advance(0); await Promise.resolve(); scheduler.advance(0); }); }
  async function archive(host: Host, titles: readonly string[], message = true) {
    const ids: string[] = [];
    for (const title of titles) {
      const row = await host.call('sessions.create', { projectId: homes.get(host)!.projectId, harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised' });
      if (message) {
        await host.call('sessions.send', { sessionId: row.sessionId, text: 'Real request' });
        await host.call('sessions.cancel', { sessionId: row.sessionId });
      }
      await host.call('sessions.update', { projectId: homes.get(host)!.projectId, sessionId: row.sessionId, title, archived: true });
      ids.push(row.sessionId);
    }
    return ids;
  }
  async function open() {
    const view = await render(<LiveApp runtime={runtime} />);
    await flush(); await flush();
    await fireEvent.press(view.getByRole('button', { name: 'Settings' })); await act(async () => jest.advanceTimersByTime(1000));
    await fireEvent.press(view.getByRole('button', { name: 'Chats' })); await act(async () => jest.advanceTimersByTime(1000)); await flush(); await flush();
    return view;
  }
  const deleted = (env: string) => calls.mock.calls.filter(([method, , options]) => method === 'sessions.delete' && options?.env === env).map(([, params]) => (params as { sessionId: string }).sessionId);
  const archivePages = (env: string) => calls.mock.calls.filter(([method, , options]) => method === 'sessions.archive' && options?.env === env).map(([, params]) => params);
  return { a, b, runtime, flush, archive, open, deleted, archivePages };
}

beforeEach(() => { jest.useFakeTimers(); jest.clearAllMocks(); });
afterEach(() => { jest.useRealTimers(); jest.restoreAllMocks(); });

const group = (view: Awaited<ReturnType<Awaited<ReturnType<typeof fixture>>['open']>>, name: string) => within(view.getByText(name).parent!.parent!);

test('a machine with one listed archive and one archived root without a message shows only the listed one and offers no Delete all', async () => {
  const f = await fixture();
  await f.archive(f.a, ['Listed chat']);
  await f.archive(f.a, ['Never messaged'], false);
  const view = await f.open();
  const a = group(view, 'Synthetic Mac');
  expect(a.getAllByTestId('archived-chat')).toHaveLength(1);
  expect(a.getByText('Listed chat')).toBeOnTheScreen();
  expect(view.queryByText('Never messaged')).toBeNull();
  expect(view.queryByRole('button', { name: 'Delete all on Synthetic Mac' })).toBeNull();
  await view.unmount();
});

test('Delete all from the first page of a larger archive deletes every listed archive on that machine and nothing on the other', async () => {
  const f = await fixture();
  const ids = await f.archive(f.a, Array.from({ length: 30 }, (_, index) => `Archived ${String(index).padStart(2, '0')}`));
  const [unlisted] = await f.archive(f.a, ['Never messaged'], false);
  const other = await f.archive(f.b, ['Other one', 'Other two']);
  const view = await f.open();
  expect(group(view, 'Synthetic Mac').getAllByTestId('archived-chat')).toHaveLength(25);
  expect(f.archivePages('a')).toEqual([{ offset: 0, limit: 25 }]);
  await fireEvent.press(view.getByRole('button', { name: 'Delete all on Synthetic Mac' })); await act(async () => jest.advanceTimersByTime(40)); await act(async () => settleSheets());
  await fireEvent.press(view.getByRole('button', { name: 'Delete all' })); await act(async () => settleSheets()); await f.flush(); await f.flush();
  expect(f.archivePages('a')[1]).toEqual({ offset: 0, limit: 500 });
  expect([...f.deleted('a')].sort()).toEqual([...ids].sort());
  expect(f.deleted('a')).not.toContain(unlisted);
  expect(f.deleted('b')).toEqual([]);
  const left = (await f.a.call('sessions.archive', { offset: 0, limit: 500 })).sessions.map(row => row.id);
  expect(left.filter(id => ids.includes(id))).toEqual([]);
  expect(group(view, 'Second Mac').getAllByTestId('archived-chat')).toHaveLength(2);
  expect((await f.b.call('sessions.archive', { offset: 0, limit: 25 })).sessions.map(row => row.id).sort()).toEqual([...other].sort());
  await view.unmount();
});

test('a cold launch with an unreachable paired machine shows that machine offline in Archive while the other loads its rows', async () => {
  const f = await fixture({ offline: true });
  await f.archive(f.a, ['Reachable chat']);
  const view = await f.open();
  await act(async () => jest.advanceTimersByTime(60_000)); await f.flush();
  expect(group(view, 'Second Mac').getByText('Second Mac is offline')).toBeOnTheScreen();
  expect(view.queryByLabelText('Loading archives on Second Mac')).toBeNull();
  expect(view.getByText('Reachable chat')).toBeOnTheScreen();
  await view.unmount();
});

test('Delete all is a 44 pt (iOS) / 48 dp (Android) pressable frame without hitSlop around a visible pill that stays 32 pt', async () => {
  const f = await fixture();
  await f.archive(f.a, ['One', 'Two']);
  const view = await f.open();
  const button = view.getByRole('button', { name: 'Delete all on Synthetic Mac' });
  expect(StyleSheet.flatten(button.props.style)).toMatchObject({ minHeight: Platform.OS === 'android' ? 48 : 44 });
  expect(button.props.hitSlop).toBeUndefined();
  const filled = button.queryAll(node => node !== button && StyleSheet.flatten(node.props.style)?.backgroundColor !== undefined);
  expect(filled).toHaveLength(1);
  expect(StyleSheet.flatten(filled[0]!.props.style)).toMatchObject({ minHeight: 32, borderRadius: 16 });
  await view.unmount();
});
