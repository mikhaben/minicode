import { ALL_ALERTS } from '@minicode/core';
import { act, fireEvent, render } from '@testing-library/react-native';
import { createMockHost, createManualScheduler } from '@minicode/host/mock';
import type { MachineAccess } from '@minicode/client';
import { createLiveRuntime } from '../app/source';
import { LiveApp } from './LiveApp';
import { Linking } from 'react-native';
import { createRouter } from '@minicode/host/router';
import { notificationsFake as fake } from '../testing/notifications';
import { liveNavigation } from './tapRouting';
import { navigationSettled } from './journeys.fixture';

beforeEach(() => { jest.useFakeTimers(); jest.clearAllMocks(); });
afterEach(() => { jest.useRealTimers(); jest.restoreAllMocks(); });

/** Two paired machines, a and b, each with this phone as a device on it; its toggles are what `saved` says. */
async function phoneFixture({ refuse }: { refuse?: string } = {}) {
  const scheduler = createManualScheduler(), router = createRouter();
  const peers = { a: createMockHost({ scenario: 'empty', environmentId: 'a', scheduler, app: 'minibot', deviceId: 'phone-a', clientKind: 'mobile' }), b: createMockHost({ scenario: 'empty', environmentId: 'b', scheduler, app: 'minibot', deviceId: 'phone-b', clientKind: 'mobile' }) };
  router.addPeer('a', peers.a); router.addPeer('b', peers.b);
  scheduler.advance(0);
  const home = await router.call('minibot.home.ensure', { harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised' }, { env: 'a' });
  await router.call('minibot.profile.update', { onboarded: true }, { env: 'a' });
  const homeB = await router.call('minibot.home.ensure', { harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised' }, { env: 'b' });
  await router.call('minibot.profile.update', { onboarded: true }, { env: 'b' });
  const project = await router.call('projects.open', { cwd: '/synthetic' }, { env: 'b' });
  const side = await router.call('sessions.create', { projectId: project.id, harness: 'claude', model: 'claude:sonnet-5', runtimeMode: 'supervised' }, { env: 'b' });
  const calls: { method: string; env?: string }[] = [];
  const recorded = Object.create(router) as typeof router;
  recorded.call = ((method: string, params: never, options?: { env?: string }) => {
    if (method === 'push.register' || method === 'push.unregister') calls.push({ method, env: options?.env });
    if (method === 'push.register' && refuse === options?.env) return Promise.reject(new Error('method not found'));
    return router.call(method as never, params, options);
  }) as typeof router.call;
  const machines: MachineAccess = { status: env => peers[env as 'a' | 'b'].status, subscribeStatus: (env, fn) => peers[env as 'a' | 'b'].onStatus(fn), subscribe: (topic, params, handlers, env, options) => router.subscribe(topic, params, handlers, { ...options, env }) };
  let toggles = ALL_ALERTS, chosen: string | null = 'a';
  const list = { machines: [{ environmentId: 'a', name: 'Atlas', baseUrl: 'https://a.test', state: 'paired' as const, history: [] }, { environmentId: 'b', name: 'Build VM', baseUrl: 'https://b.test', state: 'paired' as const, history: [] }], unsaved: false };
  const runtime = createLiveRuntime({ host: recorded, machines, preference: { read: async () => chosen, write: async value => { chosen = value; } },
    machineList: { getSnapshot: () => list, subscribe: () => () => {} },
    pair: async () => {}, retryPairing: async () => {}, reconnect() {}, disconnect: async () => {}, dispose() {}, deviceId: env => `phone-${env}`,
    cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} },
    notifications: { toggles: { read: () => toggles, write(next) { toggles = next; } } },
  });
  const flush = () => act(async () => { for (let round = 0; round < 6; round++) { scheduler.advance(0); await Promise.resolve(); } });
  return { runtime, peers, calls, home, homeB, side, flush, chosen: () => chosen, toggles: () => toggles, registers: () => calls.filter(call => call.method === 'push.register').map(call => call.env).sort() };
}
async function openNotifications(f: Awaited<ReturnType<typeof phoneFixture>>, view: Awaited<ReturnType<typeof render>>) {
  await fireEvent.press(view.getByRole('button', { name: 'Settings' })); await navigationSettled(); await f.flush();
  await fireEvent.press(view.getByRole('button', { name: /^Notifications,/ })); await navigationSettled(); await f.flush();
}
const route = () => liveNavigation.getCurrentRoute();

// R3, R6. Defect: opening the app prompts with no context, the button reaches one machine, a toggle isn't sent, or all off leaves the rows.
test('Manage notifications registers on every open machine and the toggles follow', async () => {
  const f = await phoneFixture(), view = await render(<LiveApp runtime={f.runtime} />);
  await f.flush(); await openNotifications(f, view);
  expect(f.calls.map(call => call.method)).toEqual(['push.unregister', 'push.unregister']);
  expect(fake.prompts).toBe(0);
  await fireEvent.press(view.getByRole('button', { name: 'Manage notifications' })); await f.flush();
  expect(f.registers()).toEqual(['a', 'b']);
  expect(view.getByText('Machines')).toBeOnTheScreen();
  expect(view.queryByRole('button', { name: 'Manage notifications' })).toBeNull();
  await fireEvent.press(view.getByRole('switch', { name: 'Session finished' })); await f.flush();
  expect(f.toggles()).toEqual({ attention: true, finished: false, automations: true });
  f.calls.length = 0;
  await fireEvent.press(view.getByRole('switch', { name: 'Needs attention' })); await fireEvent.press(view.getByRole('switch', { name: 'Routines' })); await f.flush();
  expect(f.calls.slice(-2).map(call => [call.method, call.env]).sort()).toEqual([['push.unregister', 'a'], ['push.unregister', 'b']]);
});

// R6. Defect: a denied phone has no way on.
test('a denied prompt keeps the card and its button opens Settings', async () => {
  const open = jest.spyOn(Linking, 'openSettings').mockResolvedValue();
  fake.answer = 'denied';
  const f = await phoneFixture(), view = await render(<LiveApp runtime={f.runtime} />);
  await f.flush(); await openNotifications(f, view);
  await fireEvent.press(view.getByRole('button', { name: 'Manage notifications' })); await f.flush();
  expect(open).not.toHaveBeenCalled();
  await fireEvent.press(view.getByRole('button', { name: 'Manage notifications' })); await f.flush();
  expect(open).toHaveBeenCalled();
});

// R10, R11. Defect: a refusal or a machine's switch stays silent; Turn on writes the wrong machine.
test('the page names what stops each machine and Turn on writes that machine', async () => {
  fake.permission = 'granted';
  const f = await phoneFixture({ refuse: 'b' });
  await f.peers.a.call('settings.set', { key: 'notifications.push', value: false });
  const view = await render(<LiveApp runtime={f.runtime} />);
  await f.flush(); await openNotifications(f, view);
  expect(view.getByText('Off on Atlas')).toBeOnTheScreen();
  expect(view.getByText('Not registered on Build VM: method not found')).toBeOnTheScreen();
  await fireEvent.press(view.getByRole('button', { name: 'Turn on' })); await f.flush();
  expect((await f.peers.a.call('settings.get', { keys: ['notifications.push'] })).values[0]).toEqual({ key: 'notifications.push', value: true });
});

// C8, R8. Defect: a tap opens a side chat in the wrong place, or an unpaired machine's forged id navigates.
test('a tap opens the conversation on its machine on a feed started before it mounts, and an unpaired machine does nothing', async () => {
  const f = await phoneFixture(), view = await render(<LiveApp runtime={f.runtime} />);
  await f.flush();
  await act(async () => { fake.tap('forged', { environmentId: 'stranger', sessionId: f.side.sessionId }); }); await f.flush();
  expect(route()?.name).toBe('Home');
  await act(async () => { fake.tap('side', { environmentId: 'b', sessionId: f.side.sessionId }); }); await f.flush(); await navigationSettled();
  expect(route()).toMatchObject({ name: 'Conversation', params: { environmentId: 'b', sessionId: f.side.sessionId } });
  expect(view.getByLabelText(/^New session, /)).toBeOnTheScreen();
});

// C8: the plan's named defect, a home tap opening it as a side chat with TaskChrome. Also: the wrong machine's Home.
test("a tap on another machine's home session lands Home on that machine, not as a side chat", async () => {
  const f = await phoneFixture(), view = await render(<LiveApp runtime={f.runtime} />);
  await f.flush();
  await act(async () => { fake.tap('home', { environmentId: 'b', sessionId: f.homeB.sessionId }); }); await f.flush(); await navigationSettled();
  expect(route()?.name).toBe('Home');
  expect(f.chosen()).toBe('b');
  expect(view.queryByText('Conversation')).toBeNull();
  expect(liveNavigation.canGoBack()).toBe(false);
});

// R8. Defect: a tap before the navigator is ready is lost.
test('a cold-start tap runs once the navigator is ready, and once', async () => {
  const f = await phoneFixture();
  fake.launchedByTap('cold', { environmentId: 'b', sessionId: f.side.sessionId });
  const again = await phoneFixture();
  await render(<LiveApp runtime={again.runtime} />);
  await again.flush(); await navigationSettled();
  expect(route()).toMatchObject({ name: 'Conversation', params: { environmentId: 'b' } });
  expect(fake.lastResponse).toBeNull();
});
