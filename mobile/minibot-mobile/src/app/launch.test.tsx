import { act, fireEvent, render } from '@testing-library/react-native';
import { Linking } from 'react-native';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { HostSession, MinibotProfile } from '@minicode/protocol';
import type { DiskCaches } from '@minicode/platform-native';
import { valueKey } from '@minicode/client';
import * as SplashScreen from 'expo-splash-screen';
import { createLiveRuntime, savedLaunch, type LiveRuntime } from './source';
import { SPLASH_HELD_MAX_MS } from './splash';
import { InstalledApp, LiveApp } from '../live/LiveApp';
import { memoryTranscripts } from '../testing/transcripts';
import { liveNavigation } from '../live/tapRouting';

const mockShown = { loading: 0 };
jest.mock('../ui/LiveDots', () => ({ LiveDots: () => { mockShown.loading++; return null; } }));
jest.mock('expo-splash-screen', () => ({ preventAutoHideAsync: jest.fn(async () => true), hideAsync: jest.fn(async () => true) }));
const mockHide = jest.fn();
jest.mock('./splash', () => ({ ...jest.requireActual<typeof import('./splash')>('./splash'), hideSplash: () => mockHide() }));
beforeEach(() => mockHide.mockClear());
const mockStart = jest.fn<{ saved: boolean; runtime: Promise<LiveRuntime> }, []>();
jest.mock('./source', () => ({ ...jest.requireActual<typeof import('./source')>('./source'), startPhoneRuntime: () => mockStart() }));

const home = { environmentId: 'a', sessionId: 'home' }, side = { environmentId: 'a', sessionId: 'side' };
const profile: MinibotProfile = { name: 'Mini', shape: 'squircle', color: '#3EF0B1', tone: 'warm', onboarded: true, updatedAt: 1, home: { sessionId: home.sessionId, projectId: 'project', cwd: '/synthetic' } };
const copy = (sessionId: string, answer: string): HostSession => ({ app: 'minibot', projectId: 'project', createdAt: 1, updatedAt: 2, revision: 3, status: 'idle', seenAt: Number.MAX_SAFE_INTEGER, session: {
  id: sessionId, cwd: '/synthetic', title: sessionId, harness: 'claude', model: 'claude:sonnet-5', modelSettings: {}, runtimeMode: 'supervised', busy: false,
  blocks: [{ id: `${sessionId}-user`, role: 'user', text: 'Saved question', turn: { runId: 'r1', state: 'settled' } }, { id: `${sessionId}-answer`, role: 'assistant', text: answer }],
} });

const connecting = { kind: 'connecting' } as const;
const machines = { machines: [{ environmentId: 'a', name: 'Synthetic', baseUrl: 'https://a.test', state: 'paired' as const, history: [] }], unsaved: false };
function savedRuntime() {
  const disk = memoryTranscripts([{ ref: home, value: copy('home', 'Saved home answer'), savedAt: 1 }, { ref: side, value: copy('side', 'Saved side answer'), savedAt: 2 }]);
  const caches: DiskCaches = { lists: { read: () => undefined, write() {}, forget() {} },
    values: { read: ((env: string, key: string) => env === 'a' && key === valueKey('minibot.profile', {}) ? { value: profile, savedAt: 1 } : undefined) as DiskCaches['values']['read'], write() {}, forget() {}, retainProjects() {} },
    drafts: { read: () => ({}), write() {}, forget() {} }, queuedSends: { read: () => [], put() {}, remove() {}, forget() {} }, flush() {}, forget() {}, sweepMachineData() {}, dropMemory() {}, dispose() {} };
  const runtime = createLiveRuntime({ host: createMockHost({ scenario: 'empty', scheduler: createManualScheduler() }), preference: { read: async () => 'a', write: async () => {} }, caches, transcriptFiles: disk.api,
    machines: { status: () => connecting, subscribeStatus: () => () => {}, subscribe: () => ({ close() {}, restart() {}, input() {} }) },
    machineList: { getSnapshot: () => machines, subscribe: () => () => {} },
    pair: async () => {}, retryPairing: async () => {}, reconnect() {}, disconnect: async () => {}, dispose() {},
  });
  return { runtime, caches };
}
async function launch() {
  const { runtime } = savedRuntime();
  await act(async () => {});
  mockShown.loading = 0;
  const view = await render(<LiveApp runtime={runtime} />);
  return { view, runtime };
}

test('a cold launch paints the saved home conversation, and then a saved side chat, with no loading state before either', async () => {
  const { view, runtime } = await launch();
  try {
    expect(view.getByText('Saved home answer')).toBeOnTheScreen();
    expect(mockShown.loading).toBe(0);
    await act(async () => { liveNavigation.navigate('Conversation', side); });
    expect(view.getByText('Saved side answer')).toBeOnTheScreen();
    expect(mockShown.loading).toBe(0);
    await view.unmount();
  } finally { runtime.dispose(); }
});

test('the installed app with a saved launch draws nothing under the held splash while starting, keeps it over the navigator’s wait for the launch link and over the saved transcript until it is placed, then hands off (defect: the root’s layout dropped the splash onto a blank navigator or a transparent transcript)', async () => {
  jest.useFakeTimers();
  const link = jest.spyOn(Linking, 'getInitialURL').mockReturnValue(new Promise(() => {}));
  let resolve!: (runtime: LiveRuntime) => void;
  mockStart.mockReturnValue({ saved: true, runtime: new Promise(done => { resolve = done; }) });
  mockShown.loading = 0;
  const view = await render(<InstalledApp />);
  try {
    expect(view.toJSON()).toBeNull();
    expect(view.queryByLabelText('Connecting to your machines')).toBeNull();
    expect(SplashScreen.preventAutoHideAsync).toHaveBeenCalledTimes(1);
    const { runtime } = savedRuntime();
    await act(async () => { resolve(runtime); });
    const root = view.root;
    if (!root) throw new Error('the live app rendered nothing to lay out');
    await fireEvent(root, 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 390, height: 844 } } });
    expect(view.queryByText('Saved home answer')).toBeNull();
    expect(mockHide).not.toHaveBeenCalled();
    await act(async () => { jest.advanceTimersByTime(150); });
    expect(view.getByText('Saved home answer')).toBeOnTheScreen();
    expect(mockShown.loading).toBe(0);
    const list = view.getByTestId('live-transcript');
    expect(list).toHaveStyle({ opacity: 0 });
    await fireEvent(root, 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 390, height: 844 } } });
    await fireEvent(list, 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 390, height: 844 } } });
    await fireEvent(list, 'contentSizeChange', 390, 2000);
    expect(list).toHaveStyle({ opacity: 0 });
    expect(mockHide).not.toHaveBeenCalled();
    await fireEvent.scroll(list, { nativeEvent: { contentOffset: { x: 0, y: 2000 - 844 }, layoutMeasurement: { width: 390, height: 844 }, contentSize: { width: 390, height: 2000 } } });
    expect(list).toHaveStyle({ opacity: 1 });
    expect(mockHide).toHaveBeenCalled();
    await view.unmount();
    runtime.dispose();
  } finally { link.mockRestore(); jest.useRealTimers(); }
});

test('a saved launch still starting at SPLASH_HELD_MAX_MS shows Connecting and hands off: the 150 ms the navigator waits for the launch link, the 600 ms feed placement deadline and 250 ms for the first render and layout (defect: a hung start holds the splash forever)', async () => {
  jest.useFakeTimers();
  mockStart.mockReturnValue({ saved: true, runtime: new Promise(() => {}) });
  const view = await render(<InstalledApp />);
  try {
    expect(SPLASH_HELD_MAX_MS).toBe(150 + 600 + 250);
    await act(async () => { jest.advanceTimersByTime(SPLASH_HELD_MAX_MS - 1); });
    expect(mockHide).not.toHaveBeenCalled();
    expect(view.toJSON()).toBeNull();
    await act(async () => { jest.advanceTimersByTime(1); });
    expect(mockHide).toHaveBeenCalled();
    expect(view.getByRole('progressbar', { name: 'Connecting to your machines' })).toBeOnTheScreen();
    await view.unmount();
  } finally { jest.useRealTimers(); }
});

test('a saved transcript whose list never reports its layout shows at the feed’s placement deadline and hands off then', async () => {
  jest.useFakeTimers();
  const { runtime } = savedRuntime();
  mockStart.mockReturnValue({ saved: true, runtime: Promise.resolve(runtime) });
  const view = await render(<InstalledApp />);
  try {
    await act(async () => { jest.advanceTimersByTime(150); });
    expect(view.getByTestId('live-transcript')).toHaveStyle({ opacity: 0 });
    expect(mockHide).not.toHaveBeenCalled();
    await act(async () => { jest.advanceTimersByTime(600); });
    expect(view.getByTestId('live-transcript')).toHaveStyle({ opacity: 1 });
    expect(mockHide).toHaveBeenCalled();
    await view.unmount();
  } finally { runtime.dispose(); jest.useRealTimers(); }
});

test('the installed app with nothing saved shows Connecting while it starts', async () => {
  mockStart.mockReturnValue({ saved: false, runtime: new Promise(() => {}) });
  const view = await render(<InstalledApp />);
  expect(view.getByRole('progressbar', { name: 'Connecting to your machines' })).toBeOnTheScreen();
  await view.unmount();
});

test('the installed app shows its startup failure even with a saved launch', async () => {
  mockStart.mockReturnValue({ saved: true, runtime: Promise.reject(new Error('Synthetic start failure')) });
  const view = await render(<InstalledApp />);
  await act(async () => {});
  expect(view.getByText('Mini couldn’t start')).toBeOnTheScreen();
  expect(view.getByText('Synthetic start failure')).toBeOnTheScreen();
  await view.unmount();
});

test('a launch counts as saved only when the machine Home opens has a saved profile', () => {
  const machine = (environmentId: string) => ({ environmentId, name: environmentId, baseUrl: `https://${environmentId}.test`, state: 'paired' as const, history: [] });
  const values = { read: ((env: string, key: string) => env === 'a' && key === valueKey('minibot.profile', {}) ? { value: profile, savedAt: 1 } : undefined) as DiskCaches['values']['read'] };
  expect(savedLaunch({ machine: 'a', machines: [machine('a'), machine('b')] }, values)).toBe(true);
  expect(savedLaunch({ machine: null, machines: [machine('a')] }, values)).toBe(true);
  expect(savedLaunch({ machine: 'b', machines: [machine('a'), machine('b')] }, values)).toBe(false);
  expect(savedLaunch({ machine: null, machines: [] }, values)).toBe(false);
});
