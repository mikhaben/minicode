import 'expo';
import './runtime';
import { act, fireEvent, render, screen } from '@testing-library/react-native';
import { Linking } from 'react-native';
import type { HostDataSource } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import App from '../../App';
import { navigationRef } from './AppNavigator';
import { loadPrefsSync, prefsSnapshot } from '../data/prefs';
import { disposeMachineData } from '../data/sourceData';
import { MOCK_MACHINE, serveMachines } from '../testing/machines';
import { notificationsFake as fake } from '../testing/notifications';

afterEach(() => { jest.restoreAllMocks(); disposeMachineData(); });

type Call = { method: string; params: unknown; env?: string };
/** Demo and Other, each as this iPhone's own paired device there, with their push calls recorded. `refuse` turns a machine's register away. */
function machines({ refuse }: { refuse?: string } = {}) {
  const scheduler = createManualScheduler(), calls: Call[] = [];
  const demo = createMockHost({ scenario: 'empty', scheduler, clientKind: 'mobile', deviceId: `phone-${MOCK_MACHINE}` });
  const other = createMockHost({ scenario: 'empty', scheduler, environmentId: 'other', clientKind: 'mobile', deviceId: 'phone-other' });
  const record = (source: HostDataSource, env: string) => Object.create(source, { call: { value: ((method, params, options) => {
    if (method.startsWith('push.') && method !== 'push.status') calls.push({ method, params, env });
    if (method === 'push.register' && refuse === env) return Promise.reject(new Error('method not found'));
    return source.call(method, params, options);
  }) as HostDataSource['call'] } }) as HostDataSource;
  serveMachines({ [MOCK_MACHINE]: record(demo, MOCK_MACHINE), other: record(other, 'other') }, { [MOCK_MACHINE]: 'Demo', other: 'Other' });
  const settle = () => act(async () => { for (let round = 0; round < 8; round++) { scheduler.advance(0); await new Promise(resolve => setTimeout(resolve, 0)); } });
  return { demo, other, calls, settle, registers: () => calls.filter(call => call.method === 'push.register').map(call => call.env).sort() };
}
async function openPage(settle: () => Promise<void>) {
  await act(async () => { (navigationRef.navigate as (name: string, params?: object) => void)('SettingsPage', { page: 'notifications' }); });
  await settle();
}
const manage = () => screen.getByRole('button', { name: 'Manage notifications' });
const toggle = (name: string) => screen.getByRole('switch', { name });
const openChat = () => navigationRef.getCurrentRoute();

// R3, R6. Defect: opening the app prompts with no context, the button reaches one machine, a toggle isn't sent or kept, or all off leaves the rows.
test('Manage notifications registers on every open machine and the toggles follow', async () => {
  const f = machines();
  await render(<App />); await f.settle();
  await openPage(f.settle);
  expect(f.calls.map(call => call.method)).toEqual(['push.unregister', 'push.unregister']);
  expect(fake.prompts).toBe(0);
  expect(screen.getByText('This iPhone has notifications turned off')).toBeOnTheScreen();
  await fireEvent.press(manage()); await f.settle();
  expect(fake.prompts).toBe(1);
  expect(f.registers()).toEqual([MOCK_MACHINE, 'other']);
  expect(screen.queryByText('This iPhone has notifications turned off')).not.toBeOnTheScreen();
  expect(screen.getByText('Machines')).toBeOnTheScreen();
  f.calls.length = 0;
  await fireEvent.press(toggle('Session finished')); await f.settle();
  expect(f.calls.map(call => call.params).at(-1)).toMatchObject({ alerts: { attention: true, finished: false, automations: true } });
  expect(prefsSnapshot().prefs.alerts.finished).toBe(false);
  await act(async () => { expect(loadPrefsSync().alerts.finished).toBe(false); });
  f.calls.length = 0;
  await fireEvent.press(toggle('Needs attention')); await fireEvent.press(toggle('Automations')); await f.settle();
  expect(f.calls.slice(-2).map(call => [call.method, call.env]).sort()).toEqual([['push.unregister', MOCK_MACHINE], ['push.unregister', 'other']]);
  expect(screen.queryByText('Machines')).not.toBeOnTheScreen();
});

// R6. Defect: a denied phone has no way to Settings, or the card stays hidden while toggles read on.
test('denied at the prompt keeps the card and its button opens Settings', async () => {
  const f = machines(), open = jest.spyOn(Linking, 'openSettings').mockResolvedValue();
  fake.answer = 'denied';
  await render(<App />); await f.settle();
  await openPage(f.settle);
  await fireEvent.press(manage()); await f.settle();
  expect(fake.prompts).toBe(1);
  expect(open).not.toHaveBeenCalled();
  await fireEvent.press(manage()); await f.settle();
  expect(open).toHaveBeenCalled();
  expect(fake.prompts).toBe(1);
  expect(f.registers()).toEqual([]);
});

// R10. Defect: a refusal, a machine's switch or Expo's last refusal stays silent on the page; Turn on writes the wrong machine.
test('the page names what stops each machine and Turn on writes that machine', async () => {
  const f = machines({ refuse: 'other' });
  fake.permission = 'granted';
  await f.demo.call('settings.set', { key: 'notifications.push', value: false });
  await render(<App />); await f.settle();
  await openPage(f.settle);
  expect(screen.getByText('Off on Demo')).toBeOnTheScreen();
  expect(screen.getByText('Not registered on Other: method not found')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Turn on' })); await f.settle();
  expect((await f.demo.call('settings.get', { keys: ['notifications.push'] })).values[0]).toEqual({ key: 'notifications.push', value: true });
  expect((await f.other.call('settings.get', { keys: ['notifications.push'] })).values[0]).toEqual({ key: 'notifications.push', value: true });
  expect(screen.queryByText('Off on Demo')).not.toBeOnTheScreen();
});

// Edge cases, token unavailable. Defect: a build with no token fails silently.
test('a token failure shows its reason', async () => {
  const f = machines();
  fake.permission = 'granted'; fake.token = new Error('no APNs on this simulator');
  await render(<App />); await f.settle();
  await openPage(f.settle);
  expect(screen.getByText('Couldn’t get a push token: no APNs on this simulator')).toBeOnTheScreen();
  expect(f.registers()).toEqual([]);
});

// R8. Defect: a tap opens nothing, the wrong machine, or an unpaired machine's forged id.
test('a tap opens the chat on its machine, and an unpaired machine does nothing', async () => {
  const f = machines();
  await render(<App />); await f.settle();
  await act(async () => { fake.tap('forged', { environmentId: 'stranger', sessionId: 's' }); });
  expect(openChat()?.name).toBe('Home');
  await act(async () => { fake.tap('real', { environmentId: 'other', sessionId: 's1' }); }); await f.settle();
  expect(openChat()).toMatchObject({ name: 'Chat', params: { machine: 'other', sessionId: 's1' } });
});

// C9: a cold-start tap runs after the navigator is ready, and once. Defect: `dispatch` before ready is dropped, or it replays at the next mount.
test('a cold-start tap waits for the navigator and does not replay', async () => {
  const f = machines();
  fake.launchedByTap('cold', { environmentId: MOCK_MACHINE, sessionId: 's1' });
  const view = await render(<App />); await f.settle();
  expect(openChat()).toMatchObject({ name: 'Chat', params: { machine: MOCK_MACHINE, sessionId: 's1' } });
  await view.unmount();
  const again = machines();
  await render(<App />); await again.settle();
  expect(openChat()?.name).toBe('Home');
});

// Edge cases, the foreground. Defect: a banner for the chat being read, or none on another screen.
test('a foreground alert is silent only on its own chat', async () => {
  const f = machines();
  await render(<App />); await f.settle();
  await act(async () => { fake.tap('t', { environmentId: 'other', sessionId: 's1' }); }); await f.settle();
  expect(await fake.present({ environmentId: 'other', sessionId: 's1' })).toMatchObject({ shouldShowBanner: false });
  expect(await fake.present({ environmentId: MOCK_MACHINE, sessionId: 's1' })).toMatchObject({ shouldShowBanner: true });
});
