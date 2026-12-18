import { ALL_ALERTS, type AlertToggles } from '@minicode/core';
import { createPhoneAlerts, createPush, holdTap, type PushTapTarget } from './push';
import { createFakeNotifications } from './pushTesting';
import type { HostStatus } from '@minicode/host';
import type { MachineAccess } from '@minicode/client';

function pushFixture({ visible = false } = {}) {
  const fake = createFakeNotifications(), onTap = jest.fn<void, [PushTapTarget]>();
  return { fake, onTap, push: () => createPush({ onTap, isVisible: () => visible, notifications: fake.module }) };
}
const settle = async () => { for (let round = 0; round < 8; round++) await Promise.resolve(); };

// R9. Defect: forged or empty tap data reaches navigation.
test('malformed tap data does not call onTap', () => {
  const f = pushFixture(); f.push();
  for (const [id, data] of [['1', null], ['2', 'text'], ['3', { environmentId: 'a' }], ['4', { environmentId: '', sessionId: 's' }], ['5', { environmentId: 'a', sessionId: 7 }]] as const) f.fake.tap(id, data);
  expect(f.onTap).not.toHaveBeenCalled();
  f.fake.tap('6', { environmentId: 'a', sessionId: 's' });
  expect(f.onTap).toHaveBeenCalledWith({ environmentId: 'a', sessionId: 's' });
});

test("an automation's alert opens the automation and always shows", async () => {
  const f = pushFixture({ visible: true }); f.push();
  f.fake.tap('1', { environmentId: 'a', automationId: '' });
  expect(f.onTap).not.toHaveBeenCalled();
  f.fake.tap('2', { environmentId: 'a', automationId: 'nightly', status: 'paused' });
  expect(f.onTap).toHaveBeenCalledWith({ environmentId: 'a', automationId: 'nightly' });
  expect(await f.fake.present({ environmentId: 'a', automationId: 'nightly' })).toMatchObject({ shouldShowBanner: true });
});

// Plan 3.1. Defect: a cold-start tap replays on the next launch, or the listener delivers it a second time.
test('a cold-start tap fires once', () => {
  const f = pushFixture();
  f.fake.launchedByTap('cold', { environmentId: 'a', sessionId: 's' });
  const push = f.push();
  expect(f.onTap).toHaveBeenCalledTimes(1);
  expect(f.fake.lastResponse).toBeNull();
  f.fake.tap('cold', { environmentId: 'a', sessionId: 's' });
  expect(f.onTap).toHaveBeenCalledTimes(1);
  push.dispose(); f.push();
  expect(f.onTap).toHaveBeenCalledTimes(1);
});

// Edge cases. Defect: a banner for the session on screen, or none on any other screen.
test('the foreground handler hides only the session on screen', async () => {
  const shown = pushFixture({ visible: false }); shown.push();
  expect(await shown.fake.present({ environmentId: 'a', sessionId: 's' })).toMatchObject({ shouldShowBanner: true, shouldShowList: true, shouldPlaySound: true });
  const hidden = pushFixture({ visible: true }); hidden.push();
  expect(await hidden.fake.present({ environmentId: 'a', sessionId: 's' })).toMatchObject({ shouldShowBanner: false, shouldShowList: false, shouldPlaySound: false });
});

// Edge cases. Defect: a simulator or a build with no project id crashes, or fails silently; the Android channel comes after the token call.
test('enable names why there is no token, and prompts only when it may', async () => {
  const none = pushFixture(); none.fake.permission = 'granted';
  none.fake.token = Object.assign(new Error('No "projectId" found'), { code: 'ERR_NOTIFICATIONS_NO_EXPERIENCE_ID' });
  expect(await none.push().enable()).toEqual({ failure: 'Couldn’t get a push token: this build has no project ID' });
  expect(none.fake.channels).toEqual(['default']);
  const failing = pushFixture(); failing.fake.permission = 'granted'; failing.fake.token = new Error('no APNs on the simulator');
  expect(await failing.push().enable()).toEqual({ failure: 'Couldn’t get a push token: no APNs on the simulator' });
  expect(failing.fake.prompts).toBe(0);
  const denied = pushFixture(); denied.fake.permission = 'denied';
  expect(await denied.push().enable()).toEqual({ failure: 'Blocked in Settings' });
  expect(denied.fake.prompts).toBe(0);
  const fresh = pushFixture();
  expect(await fresh.push().enable()).toEqual({ token: 'ExponentPushToken[fake]' });
  expect(fresh.fake.prompts).toBe(1);
});

// Plan 3.1. Defect: a token change never reaches the machines, or arrives while the switch is off.
test('a token change re-sends only while enabled', async () => {
  const f = pushFixture(), push = f.push(), seen = jest.fn();
  f.fake.permission = 'granted'; push.subscribeToken(seen);
  f.fake.rotate('ExponentPushToken[early]'); await settle();
  expect(seen).not.toHaveBeenCalled();
  await push.enable();
  f.fake.rotate('ExponentPushToken[new]'); await settle();
  expect(seen).toHaveBeenCalledWith('ExponentPushToken[new]');
  push.disable(); f.fake.rotate('ExponentPushToken[later]'); await settle();
  expect(seen).toHaveBeenCalledTimes(1);
});

// Edge cases. Defect: a tap before the navigator is ready is lost, or replays when the navigator mounts again.
test('a held tap runs once when the app is ready', () => {
  const hold = holdTap(), target = { environmentId: 'a', sessionId: 's' }, route = jest.fn();
  hold.deliver(target);
  const stop = hold.ready(route);
  expect(route).toHaveBeenCalledTimes(1);
  stop(); hold.ready(route);
  expect(route).toHaveBeenCalledTimes(1);
  hold.deliver({ environmentId: 'a', sessionId: 'next' });
  expect(route).toHaveBeenLastCalledWith({ environmentId: 'a', sessionId: 'next' });
});

const FAKE = 'ExponentPushToken[fake]';
function alertsFixture({ saved = ALL_ALERTS as AlertToggles, permission = 'undetermined' as 'granted' | 'denied' | 'undetermined', token = FAKE as string | Error } = {}) {
  const fake = createFakeNotifications(); fake.permission = permission; fake.token = token;
  const push = createPush({ onTap() {}, isVisible: () => false, notifications: fake.module });
  let toggles = saved, foreground: ((state: string) => void) | undefined;
  const call = jest.fn(async (_method: string, _params: unknown, _options: { env: string }) => ({}));
  const machines = { status: () => ({ kind: 'open' }) as HostStatus, subscribeStatus: () => () => {}, subscribe: () => { throw new Error('unused'); } } as unknown as MachineAccess;
  const alerts = createPhoneAlerts({
    push, host: { call } as never, machines, listTargets: () => [{ environmentId: 'a', name: 'Mac' }],
    appState: { addEventListener: (_event, listener) => { foreground = listener; return { remove() {} }; } },
    toggles: { read: () => toggles, write(next) { toggles = next; } },
  });
  const sent = () => call.mock.calls.map(([method, params]) => [method, params]);
  return { fake, alerts, call, sent, saved: () => toggles, foreground: async () => { foreground!('active'); await settle(); } };
}
const registered = (alerts: AlertToggles = ALL_ALERTS, token = FAKE) => ['push.register', { token, alerts }];
const NONE: AlertToggles = { attention: false, finished: false, automations: false };

// D362. Defect: opening the app shows the OS prompt with no context, or a phone nobody allowed holds a row.
test('an undecided phone never prompts on launch and holds no row', async () => {
  const f = alertsFixture(); await settle();
  expect(f.fake.prompts).toBe(0);
  expect(f.sent()).toEqual([['push.unregister', {}]]);
  expect(f.alerts.getSnapshot()).toMatchObject({ permission: 'undetermined', alerts: ALL_ALERTS });
});

// D362. Defect: the button doesn't register, or a denial still asks instead of sending the user to Settings.
test('manage asks once, then says to open Settings', async () => {
  const f = alertsFixture(); await settle(); f.call.mockClear();
  expect(await f.alerts.manage()).toBe('done'); await settle();
  expect(f.fake.prompts).toBe(1);
  expect(f.sent()).toEqual([registered()]);
  const refused = alertsFixture(); refused.fake.answer = 'denied'; await settle();
  await refused.alerts.manage(); await settle();
  expect(refused.alerts.getSnapshot()).toMatchObject({ permission: 'denied' });
  expect(refused.alerts.getSnapshot().failure).toBeUndefined();
  expect(await refused.alerts.manage()).toBe('open-settings');
  expect(refused.fake.prompts).toBe(1);
});

// D362. Defects: a machine keeps the old toggles, one toggle off stops every alert, or all off leaves a row.
test('each toggle reaches the machines, and all off unregisters', async () => {
  const f = alertsFixture({ permission: 'granted' }); await settle();
  expect(f.sent()).toEqual([registered()]);
  f.call.mockClear();
  await f.alerts.setToggle('finished', false); await settle();
  expect(f.sent()).toEqual([registered({ ...ALL_ALERTS, finished: false })]);
  f.call.mockClear();
  await f.alerts.setToggle('attention', false); await f.alerts.setToggle('automations', false); await settle();
  expect(f.sent().at(-1)).toEqual(['push.unregister', {}]);
  expect(f.saved()).toEqual(NONE);
  f.call.mockClear();
  await f.alerts.setToggle('attention', true); await settle();
  expect(f.sent().at(-1)).toEqual(registered({ ...NONE, attention: true }));
  expect(f.fake.prompts).toBe(0);
});

// Plan 3.1, Edge cases. Defect: a revoked permission keeps a live row, since Apple drops pushes silently; a re-grant needs the page again or prompts.
test('a permission found denied on foreground unregisters, and granted again re-registers with no prompt', async () => {
  const f = alertsFixture({ permission: 'granted' }); await settle();
  expect(f.sent()).toEqual([registered()]);
  f.call.mockClear();
  f.fake.permission = 'denied'; await f.foreground();
  expect(f.sent()).toEqual([['push.unregister', {}]]);
  expect(f.alerts.getSnapshot()).toMatchObject({ permission: 'denied' });
  f.call.mockClear();
  f.fake.permission = 'granted'; await f.foreground();
  expect(f.sent()).toEqual([registered()]);
  expect(f.fake.prompts).toBe(0);
});

// Edge cases: token unavailable. Defect: a launch without network unregisters a working phone.
test('a token failure shows its reason and touches no row', async () => {
  const launch = alertsFixture({ permission: 'granted', token: new Error('offline') }); await settle();
  expect(launch.sent()).toEqual([]);
  expect(launch.alerts.getSnapshot()).toMatchObject({ failure: 'Couldn’t get a push token: offline' });
  launch.fake.token = 'ExponentPushToken[back]'; await launch.foreground();
  expect(launch.sent()).toEqual([registered(ALL_ALERTS, 'ExponentPushToken[back]')]);
  expect(launch.alerts.getSnapshot().failure).toBeUndefined();
});

// Edge cases: rotated. Defect: machines keep the dead token until the next launch.
test('a rotated token reaches the machines', async () => {
  const f = alertsFixture({ permission: 'granted' }); await settle(); f.call.mockClear();
  f.fake.rotate('ExponentPushToken[rotated]'); await settle();
  expect(f.sent()).toEqual([registered(ALL_ALERTS, 'ExponentPushToken[rotated]')]);
});
