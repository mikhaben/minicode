import 'expo';
import '../../app/runtime';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import type { HostDataSource, HostStatus } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { PluginsListResult } from '@minicode/protocol';
import App from '../../../App';
import { navigationRef } from '../../app/AppNavigator';
import { loadPrefsSync, prefsSnapshot } from '../../data/prefs';
import { disposeMachineData } from '../../data/sourceData';
import { presentSheets, settle } from '../../testing/home';
import { MOCK_MACHINE, serveMachines } from '../../testing/machines';
import { DEFAULT_APPEARANCE, deriveTheme } from '@minicode/theme';

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

type Call = { machine: string; method: string; params: unknown };
function recorded(source: ReturnType<typeof createMockHost>, machine: string, calls: Call[], listing?: (value: PluginsListResult) => PluginsListResult) {
  let status: HostStatus | undefined;
  const listeners = new Set<(value: HostStatus) => void>();
  const decorated = Object.create(source, {
    status: { get: () => status ?? source.status },
    onStatus: { value: (listener: (value: HostStatus) => void) => {
      listeners.add(listener);
      const off = source.onStatus(value => { if (!status) listener(value); });
      return () => { listeners.delete(listener); off(); };
    } },
    call: { value: ((method, params, options) => {
      calls.push({ machine, method, params });
      if (method === 'plugins.list' && listing) return source.call('plugins.list', {}, options).then(listing);
      return source.call(method, params, options);
    }) as HostDataSource['call'] },
  }) as HostDataSource;
  return {
    source: decorated,
    offline() {
      status = { kind: 'failed', reason: 'stopped', message: 'Offline' };
      for (const listener of listeners) listener(status);
    },
    online() { status = undefined; for (const listener of listeners) listener(source.status); },
  };
}

async function launch(listing?: (value: PluginsListResult) => PluginsListResult) {
  const scheduler = createManualScheduler();
  const calls: Call[] = [];
  const home = createMockHost({ scenario: 'demo', scheduler });
  const peer = createMockHost({ scenario: 'demo', scheduler, environmentId: 'peer' });
  const local = recorded(home, MOCK_MACHINE, calls, listing);
  const remote = recorded(peer, 'peer', calls, value => ({ ...value, plugins: value.plugins.map(plugin => plugin.id === 'git-dirty' ? { ...plugin, name: 'Peer changes' } : plugin) }));
  serveMachines({ [MOCK_MACHINE]: local.source, peer: remote.source }, { [MOCK_MACHINE]: 'Home', peer: 'Peer' });
  await render(<App />);
  await settle(scheduler);
  await act(async () => { navigationRef.navigate('Settings'); });
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Plugins' }));
  await settle(scheduler);
  return { scheduler, calls, home, peer, local };
}

async function pickPeer(scheduler: ReturnType<typeof createManualScheduler>) {
  await fireEvent.press(screen.getByRole('button', { name: 'Plugins, machine Home' }));
  await presentSheets();
  await fireEvent.press(screen.getByRole('radio', { name: 'Peer' }));
  await settle(scheduler);
}

test("lists the selected machine's plugins", async () => {
  const world = await launch(value => ({ ...value, truncated: true }));
  expect(screen.getByText('Git changes')).toBeOnTheScreen();
  expect(screen.queryByText('./changes.sh')).toBeNull();
  expect(screen.getByText('Command exited with status 1')).toBeOnTheScreen();
  expect(screen.getByText('This folder holds more plugins than the list shows.')).toBeOnTheScreen();
  const tree = JSON.stringify(screen.toJSON());
  expect(tree.indexOf('plugin-git-dirty')).toBeLessThan(tree.indexOf('This folder holds more plugins than the list shows.'));
  await fireEvent.press(screen.getByRole('button', { name: 'Plugins, machine Home' }));
  await presentSheets();
  await fireEvent.press(screen.getByRole('radio', { name: 'Home' }));
  await settle(world.scheduler);
  const before = world.calls.filter(call => call.method === 'plugins.list' && call.machine === MOCK_MACHINE).length;
  await act(async () => world.local.offline());
  await settle(world.scheduler);
  for (const toggle of screen.getAllByRole('switch')) expect(toggle).toBeDisabled();
  await act(async () => world.local.online());
  await settle(world.scheduler);
  expect(screen.getByRole('switch', { name: 'Git changes' })).not.toBeDisabled();
  expect(world.calls.filter(call => call.method === 'plugins.list' && call.machine === MOCK_MACHINE).length).toBeGreaterThan(before);
  await pickPeer(world.scheduler);
  expect(screen.getByText('Peer changes')).toBeOnTheScreen();
  expect(screen.queryByText('Git changes')).toBeNull();
  expect(screen.queryByText('This folder holds more plugins than the list shows.')).toBeNull();
});

test('writes the id and digest to the selected machine only', async () => {
  const world = await launch();
  const originalPrefs = prefsSnapshot().prefs;
  const homeBefore = await world.home.call('settings.get', { keys: ['plugins.enabled'] });
  const plugins = (await world.peer.call('plugins.list', {})).plugins;
  const edited = plugins.find(plugin => plugin.id === 'edited')!;
  const ci = plugins.find(plugin => plugin.id === 'ci-status')!;
  const kept = { id: ci.id, digest: ci.digest };
  await act(async () => { await world.peer.call('settings.set', { key: 'plugins.enabled', value: [{ id: edited.id, digest: '0'.repeat(64) }, kept] }); });
  await settle(world.scheduler);
  const peerBefore = await world.peer.call('settings.get', { keys: ['plugins.enabled'] });
  await pickPeer(world.scheduler);
  const before = world.calls.filter(call => call.method === 'plugins.list' && call.machine === 'peer').length;
  await fireEvent.press(screen.getByRole('switch', { name: 'Edited plugin' }));
  await settle(world.scheduler);
  expect(world.calls.filter(call => call.method === 'settings.set')).toEqual([
    { machine: 'peer', method: 'settings.set', params: { key: 'plugins.enabled', value: [kept, { id: edited.id, digest: edited.digest }] } },
  ]);
  expect(screen.getByRole('switch', { name: 'Edited plugin' })).toBeChecked();
  expect(screen.queryByText('Changed since it was turned on')).toBeNull();
  expect(await world.home.call('settings.get', { keys: ['plugins.enabled'] })).toEqual(homeBefore);
  expect(await world.peer.call('settings.get', { keys: ['plugins.enabled'] })).not.toEqual(peerBefore);
  expect(world.calls.filter(call => call.method === 'plugins.list' && call.machine === 'peer').length).toBeGreaterThan(before);
  expect(prefsSnapshot().prefs).toEqual(originalPrefs);
  await fireEvent.press(screen.getByRole('switch', { name: 'Edited plugin' }));
  await settle(world.scheduler);
  expect(world.calls.filter(call => call.method === 'settings.set').at(-1)).toEqual({
    machine: 'peer', method: 'settings.set', params: { key: 'plugins.enabled', value: [kept] },
  });
  expect(screen.getByRole('switch', { name: 'Edited plugin' })).not.toBeChecked();
});

test('shows a changed plugin as off', async () => {
  await launch(value => ({ ...value, plugins: value.plugins.map(plugin => plugin.id === 'edited'
    ? { ...plugin, lastError: { at: 0, badgeKey: 'status', message: 'Older command error' } } : plugin) }));
  const row = within(screen.getByTestId('plugin-edited'));
  expect(row.getByRole('switch', { name: 'Edited plugin' })).not.toBeChecked();
  expect(row.getByText('Changed since it was turned on')).toBeOnTheScreen();
  expect(row.getByText('Changed since it was turned on')).toHaveStyle({ color: deriveTheme(DEFAULT_APPEARANCE).needs });
  expect(row.queryByText('Older command error')).toBeNull();
});

test('disables a broken plugin and prioritizes its problem over changed and runtime errors', async () => {
  const world = await launch(value => ({ ...value, plugins: value.plugins.map(plugin => plugin.id === 'broken'
    ? { ...plugin, changed: true, lastError: { at: 0, badgeKey: 'status', message: 'Older command error' } } : plugin) }));
  const row = within(screen.getByTestId('plugin-broken'));
  const toggle = row.getByRole('switch', { name: 'broken' });
  expect(toggle).toBeDisabled();
  expect(toggle).not.toBeChecked();
  expect(row.getByText('badges must contain between 1 and 4 entries')).toBeOnTheScreen();
  expect(row.queryByText('Changed since it was turned on')).toBeNull();
  expect(row.queryByText('Older command error')).toBeNull();
  await fireEvent.press(toggle);
  await settle(world.scheduler);
  expect(world.calls.filter(call => call.method === 'settings.set')).toEqual([]);
});

test('empty plugins show a short title without a folder paragraph', async () => {
  await launch(value => ({ ...value, folder: '/synthetic/empty-plugins', plugins: [] }));
  expect(screen.getByText('No plugins')).toBeOnTheScreen();
  expect(screen.queryByText(/synthetic\/empty-plugins/)).toBeNull();
  expect(screen.queryByRole('switch')).toBeNull();
});

test('plugin description stays one line beside its only control', async () => {
  await launch(value => ({ ...value, plugins: value.plugins.map(plugin => ({ ...plugin, description: `Description for ${plugin.id}` })) }));
  const row = within(screen.getByTestId('plugin-git-dirty'));
  expect(row.getByText('Description for git-dirty').props.numberOfLines).toBe(1);
  expect(row.getAllByRole('switch')).toHaveLength(1);
  expect(row.queryAllByRole('button')).toHaveLength(0);
});
