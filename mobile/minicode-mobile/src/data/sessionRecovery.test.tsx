import 'expo';
import '../app/runtime';
import { AppState } from 'react-native';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import { type HostDataSource, type SubscriptionHandlers } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { CONNECTING_SHOWN_AFTER_MS, CONNECTING_SHOWN_FOR_MS } from '@minicode/core';
import type { HostSession } from '@minicode/protocol';
import { serveDemo } from '../testing/machines';
import App from '../../App';
import { navigationRef } from '../app/AppNavigator';
import { retained } from '../app/types';
import { loadPrefsSync } from './prefs';
import { sessionState } from './sessionStore';
import { disposeMachineData } from './sourceData';
import { settle } from '../testing/home';
import { BLUR_INTENSITY } from '../ui/BlurBand';

const machineKey = 'mock-local';
const sessionId = 'recovery';
const originalState = Object.getOwnPropertyDescriptor(AppState, 'currentState')!;
const snapshot = (): HostSession => ({
  app: 'minicode', projectId: 'project-minicode', revision: 1, createdAt: 0, updatedAt: 0, status: 'idle',
  session: { id: sessionId, cwd: '/Users/demo/code/minicode', harness: 'claude', model: 'claude:opus-5-5',
    modelSettings: {}, runtimeMode: 'supervised', title: 'Recovery', blocks: [
      { id: 'ask', role: 'user', text: 'Keep this history', turn: { runId: 'run', state: 'settled' } },
      { id: 'tool', role: 'tool', title: 'Inspect retained source', kind: 'read', status: 'completed' },
      { id: 'reply', role: 'assistant', text: 'Old reply remains.' },
    ] },
});

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true, writable: true }); });
type Node = { props: { tint?: string; intensity?: number }; children: readonly (Node | string)[] };
const frosted = (node: Node | string): boolean => typeof node !== 'string' && ((node.props.tint === 'dark' && node.props.intensity === BLUR_INTENSITY) || node.children.some(frosted));

afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); Object.defineProperty(AppState, 'currentState', originalState); });

/** Chat on a session the test serves, with its session subscriptions. */
async function opened() {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  const subscriptions: SubscriptionHandlers<'session'>[] = [];
  const finishes: (() => void)[] = [];
  let active = 0;
  const decorated = Object.assign(Object.create(source) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => {
      if (topic !== 'session' || (params as { sessionId?: string }).sessionId !== sessionId) return source.subscribe(topic, params, handlers, options);
      const sessionHandlers = handlers as SubscriptionHandlers<'session'>;
      subscriptions.push(sessionHandlers);
      active++;
      let closed = false;
      const close = () => { if (!closed) { closed = true; active--; } };
      finishes.push(close);
      if (subscriptions.length === 1) queueMicrotask(() => { if (!closed) sessionHandlers.snapshot({ kind: 'snapshot', value: snapshot() }, '1'); });
      return { close, restart() {}, input() {} };
    }) as HostDataSource['subscribe'],
  });
  serveDemo(decorated);
  await render(<App />);
  await settle(scheduler);
  await act(async () => { navigationRef.navigate('Chat', { machine: machineKey, sessionId, projectId: 'project-minicode' }); });
  await settle(scheduler);
  expect(active).toBe(1);
  const marker = 'Old reply remains.';
  expect(screen.getByText(marker)).toBeOnTheScreen();
  return { scheduler, subscriptions, marker, active: () => active, end() { finishes[0](); subscriptions[0].end?.('failed'); } };
}

test('Chat keeps retained history in place under the floating resync banner until the replacement snapshot', async () => {
  const world = await opened();
  await act(async () => {
    world.subscriptions[0].event({ kind: 'delta', base: 999, value: { ...snapshot(), revision: 2 }, blocks: [] }, 'bad');
  });
  await settle(world.scheduler);
  expect(retained(sessionState(machineKey, sessionId))?.revision).toBe(1);
  expect(sessionState(machineKey, sessionId)).toMatchObject({ kind: 'error', resyncing: true });
  expect(screen.getByText(world.marker)).toBeOnTheScreen();
  expect(screen.queryByLabelText('Resyncing conversation')).not.toBeOnTheScreen();
  await act(async () => { jest.advanceTimersByTime(CONNECTING_SHOWN_AFTER_MS); });
  const banner = within(screen.getByTestId('banner-overlay')).getByLabelText('Resyncing conversation');
  expect(banner.props.testID).toBe('banner-pill');
  expect(within(banner).getByTestId('banner-spinner')).toBeOnTheScreen();
  expect(frosted(screen.getByTestId('banner-overlay'))).toBe(true);
  expect(screen.queryByRole('button', { name: 'Retry' })).not.toBeOnTheScreen();
  await act(async () => { world.subscriptions[0].snapshot({ kind: 'snapshot', value: snapshot() }, '1'); });
  await settle(world.scheduler);
  expect(screen.getByText('Resyncing conversation')).toBeOnTheScreen();
  await act(async () => { jest.advanceTimersByTime(CONNECTING_SHOWN_FOR_MS); });
  expect(screen.queryByText('Resyncing conversation')).not.toBeOnTheScreen();
  expect(screen.queryByTestId('banner-overlay')).not.toBeOnTheScreen();
  expect(screen.getByText(world.marker)).toBeOnTheScreen();
});

test('Chat retains history on a terminal end, says so in a card at the end of the feed, and Retry opens a new topic without accepting stale callbacks', async () => {
  const world = await opened();
  await act(async () => { world.end(); });
  await settle(world.scheduler);
  expect(screen.getByText(world.marker)).toBeOnTheScreen();
  const card = within(screen.getByTestId('transcript')).getByTestId('session-unavailable');
  expect(within(card).getByText('Conversation unavailable')).toBeOnTheScreen();
  expect(within(card).getByText('The machine hit an error.')).toBeOnTheScreen();
  expect(screen.queryByTestId('error-session')).not.toBeOnTheScreen();
  await fireEvent.press(within(card).getByRole('button', { name: 'Retry' }));
  await settle(world.scheduler);
  expect(world.subscriptions).toHaveLength(2);
  expect(world.active()).toBe(1);
  expect(screen.queryByTestId('session-unavailable')).not.toBeOnTheScreen();
  await act(async () => { jest.advanceTimersByTime(CONNECTING_SHOWN_AFTER_MS); });
  expect(screen.getByLabelText('Resyncing conversation')).toBeOnTheScreen();
  expect(screen.getByText(world.marker)).toBeOnTheScreen();
  await act(async () => {
    world.subscriptions[0].snapshot({ kind: 'snapshot', value: { ...snapshot(), revision: 999 } }, 'stale');
    world.subscriptions[0].end?.('not_found');
  });
  await settle(world.scheduler);
  expect(retained(sessionState(machineKey, sessionId))?.revision).toBe(1);
  expect(sessionState(machineKey, sessionId)).toMatchObject({ kind: 'error', resyncing: true });
  await act(async () => { world.subscriptions[1].snapshot({ kind: 'snapshot', value: { ...snapshot(), revision: 2 } }, '2'); });
  await settle(world.scheduler);
  expect(sessionState(machineKey, sessionId)).toMatchObject({ kind: 'ready', data: { revision: 2 } });
  await act(async () => { jest.advanceTimersByTime(CONNECTING_SHOWN_FOR_MS); });
  expect(screen.queryByText('Resyncing conversation')).not.toBeOnTheScreen();
  expect(screen.queryByTestId('session-unavailable')).not.toBeOnTheScreen();
  expect(screen.getByText(world.marker)).toBeOnTheScreen();
  await screen.unmount();
  expect(world.active()).toBe(0);
});

test('Chat keeps the history of a conversation its machine no longer has, in a card without Retry', async () => {
  const world = await opened();
  await act(async () => { world.subscriptions[0].end?.('not_found'); });
  await settle(world.scheduler);
  expect(screen.getByText(world.marker)).toBeOnTheScreen();
  const card = within(screen.getByTestId('transcript')).getByTestId('session-unavailable');
  expect(within(card).getByText('The machine can’t find it.')).toBeOnTheScreen();
  expect(within(card).queryByRole('button', { name: 'Retry' })).not.toBeOnTheScreen();
});
