import 'expo';
import '../../app/runtime';
import * as SplashScreen from 'expo-splash-screen';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import { type HostDataSource } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { HostProject, HostSessionSummary } from '@minicode/protocol';
import { serveDemo, serveMachines } from '../../testing/machines';
import { setMachines } from '../../app/hostRuntime';
import App from '../../../App';
import { machineCaches } from '../../data/clientRuntime';
import { fakeFileSystem } from '../../testing/fakeFileSystem';
import { disposeMachineData } from '../../data/sourceData';
import { presentSheets, settle } from '../../testing/home';

// Test 13 runs first: the splash hides once per app launch, which is once per module registry here.
jest.mock('expo-splash-screen', () => ({ preventAutoHideAsync: jest.fn(async () => true), hideAsync: jest.fn(async () => {}) }));

const demo = 'mock-local';
/** A daemon that never answers: status stays connecting and nothing is delivered. */
const silent: HostDataSource = {
  status: { kind: 'connecting' }, onStatus: () => () => {}, call: () => new Promise(() => {}), read: () => new Promise(() => {}),
  subscribe: () => ({ close() {}, restart() {}, input() {} }), onClientRequest: () => () => {},
  outbox: [], onOutbox: () => () => {}, retry: async () => {},
};
/** The demo daemon's real projects and rows, as a cache from an earlier launch holds them. */
async function demoSnapshot(): Promise<{ projects: HostProject[]; lists: Record<string, { summaries: HostSessionSummary[]; pinned: string[] }> }> {
  const source = createMockHost({ scenario: 'demo', scheduler: createManualScheduler() });
  const projects = await source.call('projects.list', {});
  const lists = Object.fromEntries(await Promise.all(projects.map(async project => [project.id, { summaries: await source.call('sessions.list', { projectId: project.id }), pinned: [] }] as [string, { summaries: HostSessionSummary[]; pinned: string[] }])));
  return { projects, lists };
}
function saveLists(snapshot: Awaited<ReturnType<typeof demoSnapshot>>) {
  machineCaches.lists.write(demo, { savedAt: 5, ...snapshot });
  machineCaches.flush(); machineCaches.dropMemory();
  return fakeFileSystem.files().find(uri => uri.includes('/lists/'))!;
}

beforeEach(() => { jest.useFakeTimers(); });
afterEach(() => { disposeMachineData(); jest.restoreAllMocks(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

// Perf test 13. Defects: first paint waits for the network, cached rows accept commands, or the
// splash waits for data or hides twice.
test('a cached home paints with a daemon that never answers, read-only, and hides the splash once on layout', async () => {
  saveLists(await demoSnapshot());
  serveDemo(silent);
  await render(<App />);
  const cached = screen.getByRole('button', { name: /^Review atlas-api · 4, / });
  expect(cached).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'atlas-api, 3 sessions' })).toBeOnTheScreen();
  expect(cached.props.accessibilityActions).toBeUndefined();
  expect(cached.props.onLongPress).toBeUndefined();
  expect(SplashScreen.hideAsync).not.toHaveBeenCalled();
  await fireEvent(screen.getByTestId('home-list'), 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 390, height: 844 } } });
  await fireEvent(screen.getByTestId('home-list'), 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 390, height: 844 } } });
  expect(SplashScreen.hideAsync).toHaveBeenCalledTimes(1);
});

// Perf test 15. Defect: a bad cache crashes launch or renders garbage.
test.each([['another version', JSON.stringify({ v: 99, savedAt: 1, environmentId: demo, build: '', projects: [], lists: {} })], ['corrupt JSON', '{"v": 1, "summ']])('a cache file of %s is deleted and home shows skeleton rows', async (_case, text) => {
  const file = saveLists({ projects: [], lists: {} });
  fakeFileSystem.writeText(file, text);
  serveDemo(silent);
  await render(<App />);
  expect(screen.getByLabelText('Loading sessions')).toBeOnTheScreen();
  expect(fakeFileSystem.files()).not.toContain(file);
});

test('a cached home launched before its machine token loads shows no list failure while the machine cannot answer (Defect: environment_offline drawn as a list failure over the cached rows for as long as the machine cannot answer)', async () => {
  saveLists(await demoSnapshot());
  serveDemo(silent);
  setMachines([]);
  await render(<App />);
  await act(async () => { await jest.advanceTimersByTimeAsync(20_000); });
  expect(screen.getByRole('button', { name: /^Review atlas-api · 4, / })).toBeOnTheScreen();
  expect(screen.queryByText(/unavailable/)).not.toBeOnTheScreen();
  expect(screen.queryByText('Retry')).toBeOnTheScreen();
  expect(screen.getAllByTestId('banner-card')).toHaveLength(1);
  expect(within(screen.getByTestId('banner-card')).queryByText(/Can’t load/)).not.toBeOnTheScreen();
});

test('home over an empty machine and an unreachable one whose projects are saved without rows ends loading and names the unreachable one (Defects: loading rows forever, or a raw end reason)', async () => {
  machineCaches.lists.write('studio', { savedAt: 5, projects: [{ id: 'saved-project', name: 'saved-project', cwd: '/synthetic/saved-project' }], lists: {} });
  machineCaches.flush(); machineCaches.dropMemory();
  const scheduler = createManualScheduler();
  serveMachines({ desk: createMockHost({ scenario: 'empty', environmentId: 'desk', scheduler }), studio: { ...silent, status: { kind: 'failed', reason: 'stopped', message: 'Not connected' } } }, { desk: 'Desk', studio: 'Studio' });
  await render(<App />);
  await settle(scheduler);
  await act(async () => { await jest.advanceTimersByTimeAsync(20_000); });
  expect(screen.queryByLabelText('Loading sessions')).not.toBeOnTheScreen();
  expect(screen.getByTestId('empty-sessions')).toBeOnTheScreen();
  expect(within(screen.getByTestId('banner-card')).getByText(/Studio/)).toBeOnTheScreen();
  expect(screen.queryByText(/unavailable|environment_offline/)).not.toBeOnTheScreen();
});

// D53 placeholder rows, D91. Defect: a machine that cannot answer keeps Home on loading rows forever
// instead of saying why.
test.each([
  ['an offline machine', { ...silent, status: { kind: 'failed', reason: 'stopped', message: 'Not connected' } } as HostDataSource],
  ['a failed project list', undefined],
])('home with no cache and %s shows why, not loading rows', async (_case, source) => {
  const scheduler = createManualScheduler();
  const mock = createMockHost({ scenario: 'demo', scheduler });
  // The machine ends its `projects` topic instead of listing them.
  const subscribe: HostDataSource['subscribe'] = (topic, params, handlers, options) => {
    if (topic !== 'projects') return mock.subscribe(topic, params, handlers, options);
    queueMicrotask(() => handlers.end?.('failed'));
    return { close() {}, restart() {}, input() {} };
  };
  serveDemo(source ?? Object.assign(Object.create(mock), { subscribe }) as HostDataSource);
  await render(<App />);
  await settle(scheduler);
  if (source) expect(within(screen.getByTestId('empty-unreachable')).getByRole('button', { name: 'Retry' })).toBeOnTheScreen();
  else expect(screen.getByText(/^Projects unavailable: /)).toBeOnTheScreen();
  expect(screen.queryByLabelText('Loading sessions')).not.toBeOnTheScreen();
});

// Defect: Add a project on a machine that cannot answer opens an empty folder sheet.
test('Add a project on an offline machine says to connect instead of opening the folders', async () => {
  serveDemo({ ...silent, status: { kind: 'failed', reason: 'stopped', message: 'Not connected' } });
  await render(<App />);
  await fireEvent.press(screen.getByRole('button', { name: 'All projects, Demo' }));
  await presentSheets();
  await fireEvent.press(screen.getByRole('button', { name: 'Add a project' }));
  await presentSheets();
  expect(screen.getByText('Connect to Demo to add its folders')).toBeOnTheScreen();
  expect(screen.queryByText('Folders on Demo')).not.toBeOnTheScreen();
});
