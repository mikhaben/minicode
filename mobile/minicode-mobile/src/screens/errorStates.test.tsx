import 'expo';
import '../app/runtime';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import { HostError, type HostDataSource, type SubscriptionHandlers } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { EndReason, HostDirectory, HostProject } from '@minicode/protocol';
import App from '../../App';
import { navigationRef } from '../app/AppNavigator';
import type { Routes } from '../app/types';
import { loadPrefsSync } from '../data/prefs';
import { disposeMachineData } from '../data/sourceData';
import { readProjectCatalog } from '../data/modelCatalog';
import { MotionProvider } from '../motion/MotionProvider';
import { BrowseSheet } from '../sheets/BrowseSheet';
import { ModelSheet } from '../sheets/ModelSheet';
import { settle } from '../testing/home';
import { MOCK_MACHINE, serveDemo } from '../testing/machines';

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(() => { disposeMachineData(MOCK_MACHINE); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

type Faults = { ends?: Partial<Record<string, EndReason>>; refuses?: Partial<Record<string, Error>> };
/**
 * The demo machine with faults: each topic in `ends` ends with its reason right after it opens,
 * each method in `refuses` rejects. `heal()` lifts them, so a Retry afterwards gets the real answer;
 * `end(topic, reason)` ends that topic's latest live subscription, as a machine that stops serving it.
 */
async function launch(faults: Faults = {}) {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  let live: Faults = faults;
  const opened = new Map<string, SubscriptionHandlers<never>>();
  serveDemo(Object.create(source, {
    call: { value: ((method, params, options) => {
      const refusal = live.refuses?.[method];
      return refusal ? Promise.reject(refusal) : source.call(method, params, options);
    }) as HostDataSource['call'] },
    subscribe: { value: ((topic, params, handlers, options) => {
      opened.set(topic, handlers as SubscriptionHandlers<never>);
      const reason = live.ends?.[topic];
      if (!reason) return source.subscribe(topic, params, handlers, options);
      const cancel = scheduler.setTimeout(() => handlers.end?.(reason), 0);
      return { close: cancel, restart() {}, input() {} };
    }) as HostDataSource['subscribe'] },
  }) as HostDataSource);
  await render(<App />);
  await settle(scheduler);
  return {
    scheduler,
    heal: () => { live = {}; },
    end: async (topic: string, reason: EndReason) => { await act(async () => { opened.get(topic)?.end?.(reason); }); await settle(scheduler); },
  };
}
async function go<K extends keyof Routes>(scheduler: ReturnType<typeof createManualScheduler>, name: K, ...params: Routes[K] extends undefined ? [] : [Routes[K]]) {
  await act(async () => { (navigationRef.navigate as (name: string, params?: object) => void)(name, params[0]); });
  await settle(scheduler);
}
/** The shared error state of `context`: its actual error, and whether it offers Retry. */
function errorState(context: string) {
  const state = screen.getByTestId(`error-${context}`);
  return { state, view: within(state), retry: within(state).queryByRole('button', { name: 'Retry' }) };
}
const RAW = /\b(not_found|failed|forbidden|environment_offline)\b/;

// Owner, 2026-10-13 (shot 13). Defects, per page: a failed load that still shows a gray line at the
// top of an empty page instead of the error state, a raw reason code as the explanation, Retry
// missing where the read can run again, or Retry that never reads again.
test('Settings › MCP: an ended topic is the error state in plain words, and Retry lists the servers', async () => {
  const world = await launch({ ends: { mcp: 'not_found' } });
  await go(world.scheduler, 'SettingsPage', { page: 'mcp' });
  const { view, retry } = errorState('mcp');
  expect(view.getByText('MCP servers unavailable: the machine can’t find it')).toBeOnTheScreen();
  expect(screen.queryByText(RAW)).not.toBeOnTheScreen();
  world.heal();
  await fireEvent.press(retry!);
  await settle(world.scheduler);
  expect(screen.queryByTestId('error-mcp')).not.toBeOnTheScreen();
  expect(screen.getByText('reference')).toBeOnTheScreen();
});

// D53. Defect: a topic that ends after listing replaces the servers on screen with the error page.
test('Settings › MCP keeps the servers it listed under a quiet line when its topic ends', async () => {
  const world = await launch();
  await go(world.scheduler, 'SettingsPage', { page: 'mcp' });
  expect(screen.getByText('reference')).toBeOnTheScreen();
  await world.end('mcp', 'failed');
  expect(screen.getByText('MCP servers unavailable: the machine hit an error')).toBeOnTheScreen();
  expect(screen.getByText('reference')).toBeOnTheScreen();
  expect(screen.queryByTestId('error-mcp')).not.toBeOnTheScreen();
});

test('Settings › Skills: an ended topic is the error state, and Retry lists the skills', async () => {
  const world = await launch({ ends: { skills: 'failed' } });
  await go(world.scheduler, 'SettingsPage', { page: 'skills' });
  const { view, retry } = errorState('skills');
  expect(view.getByText('Skills unavailable: the machine hit an error')).toBeOnTheScreen();
  world.heal();
  await fireEvent.press(retry!);
  await settle(world.scheduler);
  expect(screen.queryByTestId('error-skills')).not.toBeOnTheScreen();
  expect(screen.getByText('review')).toBeOnTheScreen();
});

// The accounts topic has no Retry: its watch lives as long as the app holds the machine.
test('Settings › Accounts: logins that never listed are the error state, without a button', async () => {
  const world = await launch({ ends: { accounts: 'forbidden' } });
  await go(world.scheduler, 'Accounts', { machine: MOCK_MACHINE });
  const { view, retry } = errorState('accounts');
  expect(view.getByText('Account updates unavailable: the machine won’t share it with this iPhone')).toBeOnTheScreen();
  expect(retry).toBeNull();
  expect(screen.queryByText(RAW)).not.toBeOnTheScreen();
});

test.each([
  ['Home', undefined],
  ['Archived', undefined],
  ['Settings › Projects', 'projects'],
] as const)('%s: projects that never listed are the error state, and Retry lists them', async (page, settings) => {
  const world = await launch({ ends: { projects: 'failed' } });
  if (page === 'Archived') await go(world.scheduler, 'Archived');
  if (settings) await go(world.scheduler, 'SettingsPage', { page: settings });
  const context = settings ? 'projects' : 'sessions';
  const { view, retry } = errorState(context);
  expect(view.getByText('Projects unavailable: the machine hit an error')).toBeOnTheScreen();
  world.heal();
  await fireEvent.press(retry!);
  await settle(world.scheduler);
  expect(screen.queryByTestId(`error-${context}`)).not.toBeOnTheScreen();
});

test('Notes: a list that never loaded is the error state, and Retry lists the notes', async () => {
  const world = await launch({ refuses: { 'notes.list': new HostError('Socket error', { kind: 'disconnected' }) } });
  await go(world.scheduler, 'Notes');
  const { view, retry } = errorState('notes');
  expect(view.getByText('the connection to the machine dropped (Socket error)')).toBeOnTheScreen();
  world.heal();
  await fireEvent.press(retry!);
  await settle(world.scheduler);
  expect(screen.queryByTestId('error-notes')).not.toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Review checklist' })).toBeOnTheScreen();
});

test('Automations: a list that never loaded is the error state, and Retry lists them', async () => {
  const world = await launch({ ends: { automations: 'failed' } });
  await go(world.scheduler, 'Automations');
  const { view, retry } = errorState('automations');
  expect(view.getByText('Automations unavailable: the machine hit an error')).toBeOnTheScreen();
  world.heal();
  await fireEvent.press(retry!);
  await settle(world.scheduler);
  expect(screen.queryByTestId('error-automations')).not.toBeOnTheScreen();
});

test('Chat: a conversation that never loaded is the error state, and Retry opens it', async () => {
  const world = await launch({ ends: { session: 'failed' } });
  await go(world.scheduler, 'Chat', { machine: MOCK_MACHINE, sessionId: 'session-3', projectId: 'project-minicode' });
  const { view, retry } = errorState('session');
  expect(view.getByText('Conversation unavailable: the machine hit an error')).toBeOnTheScreen();
  world.heal();
  await fireEvent.press(retry!);
  await settle(world.scheduler);
  expect(screen.queryByText('Conversation unavailable: the machine hit an error')).not.toBeOnTheScreen();
  expect(screen.queryByTestId('error-session')).not.toBeOnTheScreen();
});

test('Monitor: a failed monitor is the error state in plain words, with Retry', async () => {
  const world = await launch({ ends: { 'monitor.stats': 'failed' } });
  await go(world.scheduler, 'MachineMonitor', { machineId: MOCK_MACHINE });
  const { view, retry } = errorState('machine');
  expect(view.getByText('Monitor unavailable: the machine hit an error')).toBeOnTheScreen();
  expect(retry).not.toBeNull();
});

// Defect: a folder picker that never listed shows only a red, empty path field and no way to try again.
test('the folder picker that never listed is the error state, and Retry lists the home folder', async () => {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  serveDemo(source);
  const refused = Promise.reject(new HostError('', { wire: { code: 'timeout', message: '', retryable: true, uncertain: false } }));
  await render(<MotionProvider><BrowseSheet machineKey={MOCK_MACHINE} data={refused as Promise<HostDirectory>} resolve={jest.fn<void, [HostProject]>()} /></MotionProvider>);
  await settle(scheduler);
  const { view, retry } = errorState('folders');
  expect(view.getByText('the machine took too long to answer')).toBeOnTheScreen();
  expect(screen.queryByRole('alert')).not.toBeOnTheScreen();
  await fireEvent.press(retry!);
  await settle(scheduler);
  expect(screen.queryByTestId('error-folders')).not.toBeOnTheScreen();
  expect(screen.getByLabelText('Folder path')).toHaveDisplayValue('/Users/demo');
});

// Defect: a catalog that never loaded shows its error beside an empty sheet, with no glyph or line.
test('the model sheet that never loaded a catalog is the error state, and Retry loads it', async () => {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  const refusal = () => new HostError('Catalog read failed', { wire: { code: 'internal', message: 'Catalog read failed', retryable: false, uncertain: false } });
  let refuse = true;
  serveDemo(Object.create(source, { call: { value: ((method, params, options) => method === 'models.list' && refuse
    ? Promise.reject(refusal()) : source.call(method, params, options)) as HostDataSource['call'] } }) as HostDataSource);
  const failedRead = readProjectCatalog(MOCK_MACHINE, 'project-minicode').catch(() => {});
  scheduler.advance(0);
  await failedRead;
  await render(<MotionProvider><ModelSheet projectId="project-minicode" machine={MOCK_MACHINE} data={undefined} resolve={jest.fn()} /></MotionProvider>);
  await settle(scheduler);
  const { view, retry } = errorState('models');
  expect(view.getByText('Catalog read failed')).toBeOnTheScreen();
  refuse = false;
  await fireEvent.press(retry!);
  await settle(scheduler);
  expect(screen.queryByTestId('error-models')).not.toBeOnTheScreen();
});
