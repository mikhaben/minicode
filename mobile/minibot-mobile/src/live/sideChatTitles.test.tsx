import { act, fireEvent, render } from '@testing-library/react-native';
import { createMockHost, createManualScheduler } from '@minicode/host/mock';
import { settleSheets } from '@minicode/modals/testing';
import type { MachineAccess } from '@minicode/client';
import { createLiveRuntime } from '../app/source';
import { LiveApp } from './LiveApp';

const STORED = 'claude · Compare the two flights', SHOWN = 'Compare the two flights';

const machineSnapshot = { machines: [{ environmentId: 'a', name: 'Synthetic Mac', baseUrl: 'https://a.test', state: 'paired' as const, history: [] }], unsaved: false };

async function fixture(archived = false) {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: 'empty', environmentId: 'a', scheduler, app: 'minibot', clientKind: 'mobile' });
  scheduler.advance(0);
  const project = await host.call('projects.open', { cwd: '/synthetic' });
  const side = await host.call('sessions.create', { projectId: project.id, harness: 'claude', model: 'claude:sonnet-5', runtimeMode: 'supervised' });
  if (archived) {
    await host.call('sessions.send', { sessionId: side.sessionId, text: SHOWN });
    await host.call('sessions.cancel', { sessionId: side.sessionId });
  }
  await host.call('sessions.update', { projectId: project.id, sessionId: side.sessionId, title: STORED, ...(archived ? { archived: true } : {}) });
  await host.call('minibot.home.ensure', { harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised' });
  await host.call('minibot.profile.update', { onboarded: true });
  const machines: MachineAccess = { status: () => host.status, subscribeStatus: (_env, fn) => host.onStatus(fn), subscribe: (topic, params, handlers, env, options) => host.subscribe(topic, params, handlers, { ...options, env }) };
  const runtime = createLiveRuntime({ host, machines, preference: { read: async () => null, write: async () => {} },
    machineList: { getSnapshot: () => machineSnapshot, subscribe: () => () => {} },
    pair: async () => {}, retryPairing: async () => {}, reconnect() {}, disconnect: async () => {}, dispose() {},
    cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} },
  });
  const view = await render(<LiveApp runtime={runtime} />);
  const flush = async () => { await act(async () => { scheduler.advance(0); await Promise.resolve(); scheduler.advance(0); }); };
  await flush(); await flush();
  return { view, flush };
}
const settled = async () => { await act(async () => jest.advanceTimersByTime(1000)); await act(async () => settleSheets()); };

beforeEach(() => { jest.useFakeTimers(); });
afterEach(() => { jest.useRealTimers(); jest.restoreAllMocks(); });

test('a side chat titled from its first prompt reads without the stored "claude ·" prefix in the list, its header and its actions', async () => {
  const f = await fixture();
  await fireEvent.press(f.view.getByLabelText(/^Side chats,/)); await settled();
  await fireEvent.press(f.view.getByRole('button', { name: new RegExp(`^${SHOWN}, `) })); await settled(); await f.flush(); await settled();
  await fireEvent.press(f.view.getByRole('button', { name: `${SHOWN}, Idle` })); await settled();
  expect(f.view.getByRole('button', { name: 'Archive' })).toBeOnTheScreen();
  expect(f.view.getAllByText(SHOWN).length).toBeGreaterThan(0);
  expect(f.view.queryByText(STORED)).toBeNull();
  await f.view.unmount();
});

test('an archived side chat reads without the stored "claude ·" prefix in Archives', async () => {
  const f = await fixture(true);
  await fireEvent.press(f.view.getByRole('button', { name: 'Settings' })); await settled();
  await fireEvent.press(f.view.getByRole('button', { name: 'Chats' })); await settled(); await f.flush();
  expect(f.view.getByText(SHOWN)).toBeOnTheScreen();
  expect(f.view.queryByText(STORED)).toBeNull();
  await f.view.unmount();
});
