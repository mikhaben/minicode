import { act, fireEvent, render } from '@testing-library/react-native';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { routineChangeRequest } from '@minicode/minibot';
import { settleSheets } from '@minicode/modals/testing';
import type { MachineAccess } from '@minicode/client';
import type { AutomationUpsert } from '@minicode/protocol';
import { createLiveRuntime } from '../app/source';
import { LiveApp } from './LiveApp';

const LINE = 'Runs unattended with full access';
const MACHINES = { machines: [{ environmentId: 'a', name: 'Synthetic Mac', baseUrl: 'https://a.test', state: 'paired' as const, history: [] }], unsaved: false };

async function fixture() {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: 'empty', environmentId: 'a', scheduler, app: 'minibot', clientKind: 'mobile' });
  scheduler.advance(0);
  const home = await host.call('minibot.home.ensure', { harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised' });
  await host.call('minibot.profile.update', { onboarded: true });
  const machines: MachineAccess = { status: () => host.status, subscribeStatus: (_env, fn) => host.onStatus(fn), subscribe: (topic, params, handlers, env, options) => host.subscribe(topic, params, handlers, { ...options, env }) };
  const actual = host.call.bind(host), calls = jest.spyOn(host, 'call');
  const runtime = createLiveRuntime({ host, machines, preference: { read: async () => null, write: async () => {} },
    machineList: { getSnapshot: () => MACHINES, subscribe: () => () => {} },
    pair: async () => {}, retryPairing: async () => {}, reconnect() {}, disconnect: async () => {}, dispose() {}, deviceId: () => undefined,
    cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} },
  });
  const view = await render(<LiveApp runtime={runtime} />);
  async function flush() { await act(async () => { scheduler.advance(0); await Promise.resolve(); scheduler.advance(0); }); }
  await flush(); await flush();
  const saved = () => calls.mock.calls.filter(([method]) => method === 'automations.upsert').map(([, params]) => (params as { automation: AutomationUpsert }).automation);
  return { view, home, actual, saved, flush, calls };
}
async function settled() { await act(async () => jest.advanceTimersByTime(1000)); }
async function routines(f: Awaited<ReturnType<typeof fixture>>) {
  await fireEvent.press(f.view.getByRole('button', { name: 'Settings' })); await settled();
  await fireEvent.press(f.view.getByRole('button', { name: 'Routines' })); await settled(); await f.flush();
}
beforeEach(() => { jest.useFakeTimers(); });
afterEach(() => { jest.useRealTimers(); jest.restoreAllMocks(); });

const agentRoutine = (home: { cwd: string; sessionId: string }, runtimeMode: string) => ({ id: 'agent-routine', name: 'Agent routine', prompt: 'Watch the build', harness: 'claude', model: 'claude:opus-5-5', cwd: home.cwd, workspaceMode: 'current', reuseSession: false, runtimeMode, scheduleKind: 'daily', time: '07:30', minute: 0, dayOfWeek: 1, missedRunGraceMinutes: 720, targetSessionId: home.sessionId, enabled: true, triggerKind: 'time', triggers: [{ id: 'clock', kind: 'time', event: '', scheduleKind: 'daily', time: '07:30', minute: 0, dayOfWeek: 1 }] }) as unknown as AutomationUpsert;

test('a routine that runs with full access shows its access and the full-access line as text, with no Save or field to change it', async () => {
  const f = await fixture();
  await f.actual('automations.upsert', { automation: agentRoutine(f.home, 'full-access') });
  await routines(f);
  await fireEvent.press(f.view.getByRole('button', { name: 'Open Agent routine' })); await settled(); await f.flush();
  expect(f.view.getByText(LINE)).toBeOnTheScreen();
  expect(f.view.getByText('Full access')).toBeOnTheScreen();
  expect(f.view.getByText('Watch the build')).toBeOnTheScreen();
  expect(f.view.queryByRole('button', { name: 'Save' })).toBeNull();
  expect(f.view.queryByLabelText('Routine name')).toBeNull();
  expect(f.view.queryByLabelText('What Mini does')).toBeNull();
  expect(f.saved()).toEqual([]);
  await f.view.unmount();
});

test('a routine an agent narrowed to supervised reads Supervised and shows no full-access line', async () => {
  const f = await fixture();
  await f.actual('automations.upsert', { automation: agentRoutine(f.home, 'supervised') });
  await routines(f);
  await fireEvent.press(f.view.getByRole('button', { name: 'Open Agent routine' })); await settled(); await f.flush();
  expect(f.view.queryByText(LINE)).toBeNull();
  expect(f.view.getByText('Supervised')).toBeOnTheScreen();
  await f.view.unmount();
});

test('Ask Mini to change returns to the home chat with the routine named after what was typed, sends nothing, and Delete still reaches the daemon', async () => {
  const f = await fixture();
  await f.actual('automations.upsert', { automation: agentRoutine(f.home, 'supervised') });
  await fireEvent.changeText(f.view.getByTestId('live-composer'), 'Buy milk');
  await routines(f);
  await fireEvent.press(f.view.getByRole('button', { name: 'Open Agent routine' })); await settled(); await f.flush();
  await fireEvent.press(f.view.getByRole('button', { name: 'Ask Mini to change' })); await settled(); await f.flush();
  expect(f.view.getByTestId('live-composer')).toHaveProp('value', `Buy milk\n\n${routineChangeRequest('Agent routine')}`);
  expect(f.calls.mock.calls.filter(([method]) => method === 'automations.upsert' || method === 'sessions.send' || method === 'sessions.create')).toEqual([]);
  await routines(f);
  await fireEvent.press(f.view.getByRole('button', { name: 'Open Agent routine' })); await settled(); await f.flush();
  await fireEvent.press(f.view.getByRole('button', { name: 'Delete routine' }));
  await act(async () => { jest.advanceTimersByTime(40); }); await act(async () => settleSheets()); await f.flush();
  await fireEvent.press(f.view.getAllByRole('button', { name: 'Delete' }).at(-1)!); await f.flush(); await settled(); await f.flush();
  expect(f.calls.mock.calls.filter(([method]) => method === 'automations.delete').map(([, params]) => params)).toEqual([{ id: 'agent-routine' }]);
  await f.view.unmount();
});
