import 'expo';
import '../../app/runtime';
import { AccessibilityInfo, AppState } from 'react-native';
import { act, render, screen, within } from '@testing-library/react-native';
import type { HostDataSource } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import App from '../../../App';
import { CONNECTING_SHOWN_AFTER_MS, CONNECTING_SHOWN_FOR_MS, machineStatus, RECONNECT_GRACE_MS } from '../../app/hostRuntime';
import { loadPrefsSync } from '../../data/prefs';
import { disposeMachineData } from '../../data/sourceData';
import { settle } from '../../testing/home';
import { MOCK_MACHINE, serveDemo } from '../../testing/machines';
import { WASH_MS } from './catchUp';


type Scheduler = ReturnType<typeof createManualScheduler>;
type Pings = { host: HostDataSource; answer(): void };

function heldPings(source: ReturnType<typeof createMockHost>): Pings {
  const held: (() => void)[] = [];
  const call = ((method, params, options) => method === 'backend.ping'
    ? new Promise(resolve => { held.push(() => resolve({})); })
    : source.call(method, params, options)) as HostDataSource['call'];
  return { host: Object.assign(Object.create(source) as HostDataSource, { call }), answer() { for (const reply of held.splice(0)) reply(); } };
}
async function launch() {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  const pings = heldPings(source);
  serveDemo(pings.host);
  await render(<App />);
  return { scheduler, source, pings };
}
async function answer(pings: Pings) {
  await act(async () => {
    pings.answer();
    for (let turn = 0; turn < 4; turn++) await Promise.resolve();
  });
}
async function caughtUp(pings: Pings, scheduler: Scheduler) {
  await settle(scheduler);
  await answer(pings);
}
async function appState(...states: string[]) {
  await act(async () => {
    for (const state of states) for (const [event, listener] of jest.mocked(AppState.addEventListener).mock.calls) if (event === 'change') (listener as (next: string) => void)(state);
  });
}
const pill = () => screen.getByTestId('banner-pill');
const row = (name: string) => screen.getByRole('button', { name: new RegExp(`^${name}, `) });
const washes = () => screen.queryAllByTestId(/^wash-/);

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); jest.restoreAllMocks(); });

test('Home opens with no catching-up or up-to-date notice, before or after its machine answers, and none after a return', async () => {
  const { scheduler, pings } = await launch();
  expect(screen.queryByTestId('banner-pill')).not.toBeOnTheScreen();
  await settle(scheduler, 5_000);
  expect(row('Review atlas-api · 7')).toBeOnTheScreen();
  await answer(pings);
  expect(screen.queryByTestId('banner-pill')).not.toBeOnTheScreen();
  expect(washes()).toHaveLength(0);
  await appState('background', 'active');
  await settle(scheduler);
  expect(screen.queryByTestId('banner-pill')).not.toBeOnTheScreen();
  expect(screen.queryByText(/Catching up|Up to date/)).not.toBeOnTheScreen();
});

test('back from a short trip on an open connection, only the row that changed meanwhile washes, once, after its machine answers', async () => {
  const { scheduler, source, pings } = await launch();
  await caughtUp(pings, scheduler);
  await appState('background', 'active');
  expect(machineStatus(MOCK_MACHINE).kind).toBe('open');
  await source.call('sessions.send', { sessionId: 'session-7', text: 'Review atlas changes' });
  await settle(scheduler, 360);
  expect(row('Review atlas-api · 7').props.accessibilityLabel).toContain('Need approval');
  expect(washes()).toHaveLength(0);
  await answer(pings);
  expect(washes()).toHaveLength(1);
  expect(within(row('Review atlas-api · 7')).getByTestId('wash-needs')).toBeOnTheScreen();
  await act(async () => { jest.advanceTimersByTime(WASH_MS); });
  expect(washes()).toHaveLength(0);
  expect(screen.queryByTestId('banner-pill')).not.toBeOnTheScreen();
});

test('a dropped machine is quiet for 2 s, then one Reconnecting pill that stays 2 s past the open, and the offline card alone after 10 s', async () => {
  const { scheduler, source, pings } = await launch();
  await caughtUp(pings, scheduler);
  await act(async () => { source.simulateReconnect(); jest.advanceTimersByTime(16); });
  await act(async () => { jest.advanceTimersByTime(CONNECTING_SHOWN_AFTER_MS - 17); });
  expect(screen.queryByTestId('banner-pill')).not.toBeOnTheScreen();
  await act(async () => { jest.advanceTimersByTime(1); });
  expect(screen.getAllByTestId('banner-pill')).toHaveLength(1);
  expect(pill().props.accessibilityLabel).toBe('Reconnecting to Demo');
  await settle(scheduler);
  expect(machineStatus(MOCK_MACHINE).kind).toBe('open');
  expect(pill().props.accessibilityLabel).toBe('Reconnecting to Demo');
  await act(async () => { jest.advanceTimersByTime(CONNECTING_SHOWN_FOR_MS); });
  expect(screen.queryByTestId('banner-pill')).not.toBeOnTheScreen();
  await act(async () => { source.simulateReconnect(); jest.advanceTimersByTime(RECONNECT_GRACE_MS); });
  expect(screen.getByLabelText(/^Demo is offline/)).toBeOnTheScreen();
  expect(screen.queryByTestId('banner-pill')).not.toBeOnTheScreen();
  await settle(scheduler);
  expect(machineStatus(MOCK_MACHINE).kind).toBe('open');
  expect(screen.queryByLabelText(/^Demo is offline/)).not.toBeOnTheScreen();
  expect(screen.queryByTestId('banner-pill')).not.toBeOnTheScreen();
});

test('the header sync spinner shows during quiet catch-up and hides once live or when a floating connection banner appears', async () => {
  const { scheduler, source, pings } = await launch();
  await settle(scheduler, 5_000);
  expect(row('Review atlas-api · 7')).toBeOnTheScreen();
  const homeSpinner = screen.getByTestId('scope-sync-spinner');
  expect(homeSpinner).toBeOnTheScreen();
  expect(homeSpinner.queryAll(node => node.type === 'ActivityIndicator')).toHaveLength(1);
  expect(homeSpinner.queryAll(node => node.type === 'RNSVGSvgView')).toHaveLength(0);
  expect(screen.getByLabelText('Updating')).toBeOnTheScreen();
  await answer(pings);
  expect(screen.queryByTestId('scope-sync-spinner')).not.toBeOnTheScreen();

  await appState('background', 'active');
  expect(screen.getByTestId('scope-sync-spinner')).toBeOnTheScreen();
  await answer(pings);
  expect(screen.queryByTestId('scope-sync-spinner')).not.toBeOnTheScreen();

  await act(async () => { source.simulateReconnect(); jest.advanceTimersByTime(16); });
  await act(async () => { jest.advanceTimersByTime(CONNECTING_SHOWN_AFTER_MS - 17); });
  expect(screen.queryByTestId('banner-pill')).not.toBeOnTheScreen();
  expect(screen.getByTestId('scope-sync-spinner')).toBeOnTheScreen();

  await act(async () => { jest.advanceTimersByTime(1); });
  expect(screen.getByTestId('banner-pill')).toBeOnTheScreen();
  expect(screen.queryByTestId('scope-sync-spinner')).not.toBeOnTheScreen();

  await settle(scheduler);
  await act(async () => { jest.advanceTimersByTime(CONNECTING_SHOWN_FOR_MS); });
  await answer(pings);
  expect(screen.queryByTestId('banner-pill')).not.toBeOnTheScreen();
  expect(screen.queryByTestId('scope-sync-spinner')).not.toBeOnTheScreen();
});

test('the Home header flower loader stays visible and stops animating under Reduce Motion', async () => {
  jest.spyOn(AccessibilityInfo, 'isReduceMotionEnabled').mockResolvedValue(true);
  const { scheduler } = await launch();
  await settle(scheduler, 5_000);
  const spinner = screen.getByTestId('scope-sync-spinner');
  const [indicator] = spinner.queryAll(node => node.type === 'ActivityIndicator');
  expect(indicator).toBeDefined();
  expect(indicator!.props.animating).toBe(false);
  expect(indicator!.props.hidesWhenStopped).toBe(false);
});
