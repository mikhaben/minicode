import { act, fireEvent, render } from '@testing-library/react-native';
import * as Clipboard from 'expo-clipboard';
import { presentedSheets } from '@minicode/modals/testing';
import { createMockHost, createManualScheduler } from '@minicode/host/mock';
import type { MachineAccess } from '@minicode/client';
import { createLiveRuntime } from '../app/source';
import { LiveApp } from './LiveApp';

beforeEach(() => jest.useFakeTimers());
afterEach(() => jest.useRealTimers());

// Defects: the monitor stays on the machine page, or its row shows while offline.
test('the machine page groups its rows, and Monitor and History each push their own page', async () => {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: 'empty', environmentId: 'a', scheduler, app: 'minibot', clientKind: 'mobile' });
  scheduler.advance(0);
  const machines: MachineAccess = { status: () => host.status, subscribeStatus: (_env, fn) => host.onStatus(fn), subscribe: (topic, params, handlers, env, options) => host.subscribe(topic, params, handlers, { ...options, env }) };
  const history = Array.from({ length: 25 }, (_, index) => ({ event: index === 0 ? 'disconnected' as const : 'paired' as const, ...(index === 0 ? { actor: 'machine' as const } : {}), at: Date.now() - index * 86_400_000 }));
  const snapshot = { machines: [{ environmentId: 'a', name: 'This Mac', baseUrl: 'https://a.test', state: 'paired' as const, history }], unsaved: false };
  const runtime = createLiveRuntime({ host, machines, synthetic: true, preference: { read: async () => null, write: async () => {} }, machineList: { getSnapshot: () => snapshot, subscribe: () => () => {} }, pair: async () => {}, retryPairing: async () => {}, reconnect() {}, disconnect: async () => {}, dispose() {}, cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} } });
  const view = await render(<LiveApp runtime={runtime} previewPath="machines" />);
  const settle = () => act(async () => { scheduler.advance(0); jest.advanceTimersByTime(1000); });
  await settle();
  expect(view.getByRole('button', { name: 'Add a machine' })).toBeOnTheScreen();
  // Defect: Copy debug info copies nothing, or leaves out a machine's id and connection.
  await fireEvent.press(view.getByRole('button', { name: 'Copy debug info' })); await settle();
  const copied = jest.mocked(Clipboard.setStringAsync).mock.lastCall![0];
  expect(copied).toContain('Machine: This Mac');
  expect(copied).toContain('Id: a');
  expect(copied).toContain('Connection: open');
  await fireEvent.press(view.getByRole('button', { name: 'Open This Mac' })); await settle();
  expect(view.getByRole('button', { name: 'Disconnect' })).toBeOnTheScreen();
  expect(presentedSheets()).toHaveLength(0);
  expect(view.queryByRole('progressbar', { name: 'Memory used' })).toBeNull();
  await act(async () => { scheduler.advance(200); });
  expect(view.getByText(/^Online · up /)).toBeOnTheScreen();
  // Defect: the phone never says which backend a machine runs.
  expect(view.getByText('Backend build')).toBeOnTheScreen();
  expect(view.getByText('mock')).toBeOnTheScreen();
  // Owner's mock: a meter tile per reading, with its share and the amounts under it; the mock's first reading lands after
  // its 200 ms warm-up (D12). Defect: the Monitor page loses its meters.
  await fireEvent.press(view.getByRole('button', { name: 'Monitor' })); await settle();
  expect(view.getByRole('progressbar', { name: 'Memory used' })).toBeOnTheScreen();
  await act(async () => { scheduler.advance(200); });
  expect(view.getByText('4 GB of 16 GB')).toBeOnTheScreen();
  const back = async (control: string, role = 'button') => {
    let page = view.getByRole(role as 'button', { name: control });
    while (!page.props.onAccessibilityEscape) page = page.parent!;
    await fireEvent(page, 'accessibilityEscape'); await settle();
  };
  await back('Memory used', 'progressbar');
  await fireEvent.press(view.getByRole('button', { name: 'History' })); await settle();
  expect(view.getByText('Disconnected by This Mac')).toBeOnTheScreen();
  expect(view.getAllByText('Paired')).toHaveLength(19);
  await fireEvent.press(view.getByRole('button', { name: 'Show 5 older' })); await settle();
  expect(view.getAllByText('Paired')).toHaveLength(24);
  expect(view.queryByRole('button', { name: /older/ })).toBeNull();
  await view.unmount();
});
// Owner, 2026-10-30: a machine paired before history was recorded has no events. Defect: its History row disappears, or its page draws an empty list.
test('Monitor leaves the machine page while it is offline, and a machine with no events keeps History with an empty page', async () => {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: 'empty', environmentId: 'a', scheduler, app: 'minibot', clientKind: 'mobile' });
  scheduler.advance(0);
  const machines: MachineAccess = { status: () => host.status, subscribeStatus: (_env, fn) => host.onStatus(fn), subscribe: (topic, params, handlers, env, options) => host.subscribe(topic, params, handlers, { ...options, env }) };
  const snapshot = { machines: [{ environmentId: 'a', name: 'This Mac', baseUrl: 'https://a.test', state: 'paired' as const, history: [] }], unsaved: false };
  const runtime = createLiveRuntime({ host, machines, synthetic: true, preference: { read: async () => null, write: async () => {} }, machineList: { getSnapshot: () => snapshot, subscribe: () => () => {} }, pair: async () => {}, retryPairing: async () => {}, reconnect() {}, disconnect: async () => {}, dispose() {}, cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} } });
  const view = await render(<LiveApp runtime={runtime} previewPath="machines/a" />);
  const settle = () => act(async () => { scheduler.advance(0); jest.advanceTimersByTime(1000); });
  await settle();
  expect(view.getByRole('button', { name: 'Monitor' })).toBeOnTheScreen();
  expect(view.getByRole('button', { name: 'History' })).toBeOnTheScreen();
  await act(async () => { host.simulateReconnect(); });
  expect(view.queryByRole('button', { name: 'Monitor' })).toBeNull();
  await fireEvent.press(view.getByRole('button', { name: 'History' })); await settle();
  expect(view.getByText('No history yet')).toBeOnTheScreen();
  await view.unmount();
});
