import 'expo';
import '../../app/runtime';
import { act, fireEvent, render, screen } from '@testing-library/react-native';
import type { HostDataSource, HostStatus } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import App from '../../../App';
import { navigationRef } from '../../app/AppNavigator';
import { loadPrefsSync, prefsSnapshot, updatePrefs } from '../../data/prefs';
import { disposeMachineData } from '../../data/sourceData';
import { pair, sheetFrames, wire } from '../../testing/hostWire';
import { MOCK_MACHINE, serveMachines } from '../../testing/machines';

const originalFetch = globalThis.fetch;
const originalSocket = globalThis.WebSocket;
afterEach(() => { globalThis.fetch = originalFetch; globalThis.WebSocket = originalSocket; jest.restoreAllMocks(); jest.clearAllMocks(); disposeMachineData(); });

/** A machine whose connection never opens. */
function offline(source: HostDataSource): HostDataSource {
  const status: HostStatus = { kind: 'reconnecting', attempt: 1, lastError: { reason: 'disconnected', message: 'offline' }, nextRetryAt: null };
  return Object.create(source, { status: { get: () => status }, onStatus: { value: () => () => {} } }) as HostDataSource;
}

/** Demo, connected as this iPhone's device `phone-mock-local`, and Gateway, offline; Machines › This iPhone open. */
async function served() {
  const scheduler = createManualScheduler();
  const demo = createMockHost({ scenario: 'demo', scheduler, clientKind: 'mobile', deviceId: `phone-${MOCK_MACHINE}` });
  const calls: { method: string; params: unknown; env?: string }[] = [];
  const record = (source: HostDataSource) => Object.create(source, { call: { value: ((method, params, options) => { calls.push({ method, params, env: options?.env }); return source.call(method, params, options); }) as HostDataSource['call'] } }) as HostDataSource;
  serveMachines({ [MOCK_MACHINE]: record(demo), gateway: record(offline(createMockHost({ scenario: 'empty', scheduler, environmentId: 'gateway' }))) }, { [MOCK_MACHINE]: 'Demo', gateway: 'Gateway' });
  await render(<App />);
  const settle = () => act(async () => { for (let round = 0; round < 6; round++) { scheduler.advance(0); await new Promise(resolve => setTimeout(resolve, 0)); } });
  await settle();
  await fireEvent.press(screen.getByRole('button', { name: 'Settings' }));
  await fireEvent.press(screen.getByRole('button', { name: 'Machines' }));
  await settle();
  await fireEvent.press(screen.getByRole('button', { name: 'Minicode iPhone' }));
  const device = () => {
    let devices: { deviceId: string; name: string; icon?: string | null }[] = [];
    const subscription = demo.subscribe('auth.devices', {}, { snapshot: value => { devices = value.devices; }, event() {} });
    scheduler.advance(0);
    subscription.close();
    return devices.find(entry => entry.deviceId === `phone-${MOCK_MACHINE}`);
  };
  return { calls, settle, device };
}

// Defect: the phone doesn't say which build of the app is running.
test("This iPhone shows the build its bundler stamped", async () => {
  (globalThis as { __APP_RELEASE__?: unknown }).__APP_RELEASE__ = { version: '0.1.0', stamp: { committedAt: 1, commit: '5d0e7b2c9a1f', dirty: false } };
  try {
    await served();
    expect(screen.getByText('0.1.0 · 5d0e7b2')).toBeOnTheScreen();
  } finally { delete (globalThis as { __APP_RELEASE__?: unknown }).__APP_RELEASE__; }
});
// Backend D241. Defects: the phone renames itself only locally, writes another device's record, waits
// on an offline machine, or hides which machine kept the old name.
test("This iPhone renames the phone and picks its icon on each connected machine, and names the machine that is offline", async () => {
  const { calls, settle, device } = await served();
  await fireEvent.press(screen.getByRole('button', { name: 'Name' }));
  await sheetFrames();
  await fireEvent.changeText(screen.getByLabelText('iPhone name'), ' Desk phone ');
  await fireEvent.press(screen.getByRole('button', { name: 'Save' }));
  await settle();
  expect(calls.filter(call => call.method === 'auth.devices.update')).toEqual([{ method: 'auth.devices.update', params: { deviceId: `phone-${MOCK_MACHINE}`, name: 'Desk phone' }, env: MOCK_MACHINE }]);
  expect(device()).toMatchObject({ name: 'Desk phone' });
  expect(prefsSnapshot().prefs.device).toEqual({ name: 'Desk phone', updatedAt: expect.any(Number) });
  expect(screen.getByText('Not updated on Gateway: offline')).toBeOnTheScreen();

  await fireEvent.press(screen.getByRole('button', { name: 'Icon phone' }));
  await sheetFrames();
  expect(screen.getByRole('radio', { name: 'phone' })).toBeChecked();
  await fireEvent.press(screen.getByRole('radio', { name: 'coffee' }));
  await settle();
  expect(device()).toMatchObject({ name: 'Desk phone', icon: 'coffee' });
  expect(prefsSnapshot().prefs.device).toEqual({ name: 'Desk phone', icon: 'coffee', updatedAt: expect.any(Number) });
  expect(screen.getByRole('button', { name: 'Icon coffee' })).toBeOnTheScreen();
  await act(async () => { navigationRef.goBack(); });
  expect(screen.getByRole('button', { name: 'Desk phone' })).toBeOnTheScreen();
});

// Defect: a name the machines would refuse is saved on the phone, then refused by every machine one by one.
test('a name over device_name_chars is refused on the phone, naming the limit', async () => {
  const { calls, settle } = await served();
  await fireEvent.press(screen.getByRole('button', { name: 'Name' }));
  await sheetFrames();
  await fireEvent.changeText(screen.getByLabelText('iPhone name'), 'x'.repeat(65));
  await fireEvent.press(screen.getByRole('button', { name: 'Save' }));
  await settle();
  expect(await screen.findByText('A device name is too long: device_name_chars=64, asked for 65')).toBeOnTheScreen();
  expect(calls.filter(call => call.method === 'auth.devices.update')).toEqual([]);
  expect(prefsSnapshot().prefs.device).toEqual({ name: 'Minicode iPhone', updatedAt: 0 });
});

// D252. Defect: a new pairing sends "Minicode iPhone" or leaves the machine without the phone's
// icon, or a hello leaves them out.
test('pairing and every hello send the saved name and icon', async () => {
  const fixture = wire();
  loadPrefsSync();
  updatePrefs({ device: { name: 'Desk phone', icon: 'coffee', updatedAt: 5000 } });
  const fetch = jest.mocked(globalThis.fetch);
  await render(<App />);
  await pair();
  const body = JSON.parse((fetch.mock.calls.find(([url]) => String(url).endsWith('/auth/pair')) as unknown as [string, { body: string }])[1].body);
  expect(body.device).toMatchObject({ name: 'Desk phone', icon: 'coffee', updatedAt: 5000 });
  expect(fixture.hellos.at(-1)).toMatchObject({ name: 'Desk phone', device: { name: 'Desk phone', icon: 'coffee', updatedAt: 5000 } });
});
