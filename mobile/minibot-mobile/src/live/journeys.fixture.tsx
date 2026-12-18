import { act, fireEvent, render, within } from '@testing-library/react-native';
import { createMockHost, createManualScheduler } from '@minicode/host/mock';
import type { MachineAccess } from '@minicode/client';
import { createLiveRuntime } from '../app/source';
import { LiveApp } from './LiveApp';
import { settleSheets } from '@minicode/modals/testing';

/** `watch` spies on every call from the first render; tests that replace `host.call` themselves leave it off. `noAgents`: every CLI is missing. */
/** `homeless`: onboarded as Nova with no home yet, as while an ensure makes a deleted one again; `refuseEnsure` refuses the first ensure with that message. */
type FixtureOptions = { modelPicker?: Parameters<typeof createLiveRuntime>[0]['modelPicker']; identity?: Parameters<typeof createLiveRuntime>[0]['identity']; onboarded?: boolean; homeless?: boolean; refuseEnsure?: string; deviceId?: string; watch?: boolean; noAgents?: boolean; history?: boolean };
export async function fixture(scenario: 'empty' | 'agents' = 'empty', { modelPicker, identity, onboarded = true, homeless = false, refuseEnsure, deviceId, watch = false, noAgents = false, history = false }: FixtureOptions = {}) {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario, environmentId: 'a', scheduler, app: 'minibot', deviceId, clientKind: 'mobile' });
  scheduler.advance(0);
  const project = await host.call('projects.open', { cwd: '/synthetic' });
  const side = await host.call('sessions.create', { projectId: project.id, harness: 'claude', model: 'claude:sonnet-5', runtimeMode: 'supervised' });
  await host.call('sessions.update', { projectId: project.id, sessionId: side.sessionId, title: 'Real conversation' });
  const home = onboarded ? await host.call('minibot.home.ensure', { harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised' }) : undefined;
  if (onboarded) await host.call('minibot.profile.update', { onboarded: true });
  if (history && home) {
    await host.call('sessions.send', { sessionId: home.sessionId, text: 'Existing history' });
    await host.call('sessions.cancel', { sessionId: home.sessionId });
  }
  if (homeless) await host.call('minibot.profile.update', { name: 'Nova', onboarded: true });
  const machines: MachineAccess = { status: () => host.status, subscribeStatus: (_env, fn) => host.onStatus(fn), subscribe: (topic, params, handlers, env, options) => host.subscribe(topic, params, handlers, { ...options, env }) };
  const actual = host.call.bind(host), calls = watch || noAgents || refuseEnsure ? jest.spyOn(host, 'call') : undefined;
  let refusal = refuseEnsure;
  if (refusal) calls!.mockImplementation((async (method, params, options) => {
    if (method === 'minibot.home.ensure' && refusal) { const reason = refusal; refusal = undefined; throw new Error(reason); }
    return actual(method, params, options);
  }) as typeof host.call);
  if (noAgents) calls!.mockImplementation((async (method, params, options) => method === 'models.list'
    ? { models: {}, errors: {} }
    : actual(method, params, options)) as typeof host.call);
  const runtime = createLiveRuntime({ host, machines, preference: { read: async () => null, write: async () => {} },
    machineList: { getSnapshot: () => machineSnapshot, subscribe: () => () => {} },
    pair: async () => {}, retryPairing: async () => {}, reconnect() {}, disconnect: async () => {}, dispose() {}, deviceId: () => deviceId, identity, modelPicker,
    cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} },
  });
  const view = await render(<LiveApp runtime={runtime} />);
  async function flush() { await act(async () => { scheduler.advance(0); await Promise.resolve(); scheduler.advance(0); }); }
  await flush(); await flush();
  return { view, runtime, host, scheduler, created: { sessionId: home?.sessionId ?? '' }, home, side, project, calls, actual, flush };
}
export const machineSnapshot = { machines: [{ environmentId: 'a', name: 'Synthetic Mac', baseUrl: 'https://a.test', state: 'paired' as const, history: [] }], unsaved: false };
export async function navigationSettled() { await act(async () => jest.advanceTimersByTime(1000)); }
export async function settings(f: Awaited<ReturnType<typeof fixture>>, page: string) {
  await fireEvent.press(f.view.getByRole('button', { name: 'Settings' })); await navigationSettled();
  await fireEvent.press(f.view.getByRole('button', { name: page })); await navigationSettled(); await f.flush();
}
export async function sheetOpened() { await act(async () => jest.advanceTimersByTime(40)); await act(async () => settleSheets()); }
/** Opens a session from the Side chats sheet. */
export async function openSide(f: Awaited<ReturnType<typeof fixture>>, title: string) {
  await fireEvent.press(f.view.getByLabelText(/^Side chats,/)); await sheetOpened();
  await fireEvent.press(f.view.getByRole('button', { name: new RegExp(`^${title.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}, `) })); await act(async () => settleSheets()); await f.flush();
  await navigationSettled();
}
export async function openChild(f: Awaited<ReturnType<typeof fixture>>, title: string) {
  await fireEvent.press(f.view.getAllByRole('button', { name: /^Sub-agents,/ }).at(-1)!); await sheetOpened();
  const name = new RegExp(`^${title},`);
  if (!f.view.queryByRole('button', { name })) await fireEvent.press(f.view.getByRole('button', { name: /^Earlier,/ }));
  await fireEvent.press(f.view.getByRole('button', { name }));
  await act(async () => settleSheets()); await f.flush(); await navigationSettled();
  expect(f.view.queryByTestId('subagents-sheet')).not.toBeOnTheScreen();
}
/** The page on top of the stack; the pages under it stay mounted. */
export const topConversation = (view: Awaited<ReturnType<typeof render>>) => within(view.getAllByTestId('conversation').at(-1)!);
/** Leaves a page the way iOS's accessibility escape and Android's Back do. */
export async function leave(from: ReturnType<Awaited<ReturnType<typeof render>>['getByTestId']>) {
  let node = from;
  while (!node.props.onAccessibilityEscape) node = node.parent!;
  await act(async () => node.props.onAccessibilityEscape()); await navigationSettled();
}
export async function archiveWithMessage(f: Awaited<ReturnType<typeof fixture>>, sessionId: string, title?: string) {
  await act(async () => {
    await f.host.call('sessions.send', { sessionId, text: 'Real request' });
    await f.host.call('sessions.cancel', { sessionId });
    await f.host.call('sessions.update', { sessionId, projectId: f.project.id, archived: true, ...(title ? { title } : {}) });
  });
  await f.flush();
}
export async function archivedActions(f: Awaited<ReturnType<typeof fixture>>, title: string) {
  await fireEvent(f.view.getByLabelText(new RegExp(`^${title}(, |$)`)), 'longPress'); await sheetOpened();
}
