import 'expo';
import '../app/runtime';
import { AppState, StyleSheet } from 'react-native';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import { type HostDataSource, type SubscriptionHandlers } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { CONNECTING_SHOWN_AFTER_MS, CONNECTING_SHOWN_FOR_MS } from '@minicode/core';
import type { HostSession } from '@minicode/protocol';
import { controlledConnection, serveDemo, serveMachines } from '../testing/machines';
import App from '../../App';
import { navigationRef } from '../app/AppNavigator';
import { retained } from '../app/types';
import { loadPrefsSync, updatePrefs } from './prefs';
import { sessionState } from './sessionStore';
import { disposeMachineData } from './sourceData';
import { settle } from '../testing/home';
import { swipeBack } from '../testing/navigation';
import { BLUR_INTENSITY } from '../ui/BlurBand';
import { RECONNECT_GRACE_MS } from '../app/hostRuntime';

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
  const heldPings: { resolve(): void; reject(error: Error): void; signal?: AbortSignal }[] = [];
  const decorated = Object.assign(Object.create(source) as HostDataSource, {
    call: ((method, params, options) => method === 'backend.ping'
      ? new Promise((resolve, reject) => { heldPings.push({ resolve: () => resolve({}), reject, ...(options?.signal ? { signal: options.signal } : {}) }); })
      : source.call(method, params, options)) as HostDataSource['call'],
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
  return {
    scheduler,
    source,
    subscriptions,
    marker,
    active: () => active,
    end() { finishes[0](); subscriptions[0].end?.('failed'); },
    async answerPings() {
      await act(async () => {
        for (const pending of heldPings.splice(0)) pending.resolve();
        for (let turn = 0; turn < 4; turn++) await Promise.resolve();
      });
    },
    async failPings() {
      await act(async () => {
        for (const pending of heldPings.splice(0)) pending.reject(new Error('ping failed'));
        for (let turn = 0; turn < 4; turn++) await Promise.resolve();
      });
    },
    heldPings,
  };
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
  const chatSpinner = screen.getByTestId('chat-sync-spinner');
  expect(chatSpinner).toBeOnTheScreen();
  expect(chatSpinner.queryAll(node => node.type === 'ActivityIndicator')).toHaveLength(1);
  await act(async () => { jest.advanceTimersByTime(CONNECTING_SHOWN_AFTER_MS); });
  const banner = within(screen.getByTestId('banner-overlay')).getByLabelText('Resyncing conversation');
  expect(banner.props.testID).toBe('banner-pill');
  expect(screen.queryByTestId('chat-sync-spinner')).not.toBeOnTheScreen();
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
  expect(screen.queryByTestId('chat-sync-spinner')).not.toBeOnTheScreen();
});

test('Chat header shows the flower loader during short drop, fast restore and foreground return, yields to the banner, and ignores other machines', async () => {
  const world = await opened();
  await world.answerPings();
  expect(screen.queryByTestId('chat-sync-spinner')).not.toBeOnTheScreen();

  await act(async () => {
    for (const [event, listener] of jest.mocked(AppState.addEventListener).mock.calls) if (event === 'change') (listener as (next: string) => void)('background');
    for (const [event, listener] of jest.mocked(AppState.addEventListener).mock.calls) if (event === 'change') (listener as (next: string) => void)('active');
  });
  expect(screen.getByTestId('chat-sync-spinner')).toBeOnTheScreen();
  await world.answerPings();
  expect(screen.queryByTestId('chat-sync-spinner')).not.toBeOnTheScreen();

  await act(async () => {
    for (const [event, listener] of jest.mocked(AppState.addEventListener).mock.calls) if (event === 'change') (listener as (next: string) => void)('background');
    for (const [event, listener] of jest.mocked(AppState.addEventListener).mock.calls) if (event === 'change') (listener as (next: string) => void)('active');
  });
  expect(screen.getByTestId('chat-sync-spinner')).toBeOnTheScreen();
  await world.failPings();
  expect(screen.queryByTestId('chat-sync-spinner')).not.toBeOnTheScreen();

  await act(async () => { world.source.simulateReconnect(); jest.advanceTimersByTime(16); });
  await act(async () => { jest.advanceTimersByTime(CONNECTING_SHOWN_AFTER_MS - 17); });
  expect(screen.queryByTestId('banner-pill')).not.toBeOnTheScreen();
  expect(screen.getByTestId('chat-sync-spinner')).toBeOnTheScreen();

  await act(async () => { jest.advanceTimersByTime(1); });
  expect(screen.getByTestId('banner-pill')).toBeOnTheScreen();
  expect(screen.queryByTestId('chat-sync-spinner')).not.toBeOnTheScreen();

  await settle(world.scheduler);
  await act(async () => { world.subscriptions[0].snapshot({ kind: 'snapshot', value: snapshot() }, '2'); });
  await settle(world.scheduler);
  await act(async () => { jest.advanceTimersByTime(CONNECTING_SHOWN_FOR_MS); });
  expect(screen.queryByTestId('banner-pill')).not.toBeOnTheScreen();
  expect(screen.queryByTestId('chat-sync-spinner')).not.toBeOnTheScreen();

  await screen.unmount();
  disposeMachineData();
  const scheduler = createManualScheduler();
  const first = createMockHost({ scenario: 'demo', scheduler, environmentId: 'alpha' });
  const second = createMockHost({ scenario: 'demo', scheduler, environmentId: 'beta' });
  serveMachines({ alpha: first, beta: second }, { alpha: 'Alpha', beta: 'Beta' });
  await render(<App />);
  await settle(scheduler);
  await act(async () => { navigationRef.navigate('Chat', { machine: 'alpha', sessionId: 'session-rich', projectId: 'project-minicode' }); });
  await settle(scheduler);
  expect(screen.queryByTestId('chat-sync-spinner')).not.toBeOnTheScreen();
  await act(async () => { second.simulateReconnect(); jest.advanceTimersByTime(16); });
  expect(screen.queryByTestId('chat-sync-spinner')).not.toBeOnTheScreen();
});

test('floating banners keep the exact same top Y across Home and Chat transitions with top-anchored bubbles and move those bubbles below the overlay', async () => {
  updatePrefs({ agentBubble: 'top-left' });
  const scheduler = createManualScheduler();
  const raw = createMockHost({ scenario: 'agents', scheduler });
  const link = controlledConnection(raw);
  serveDemo(link.source);
  await render(<App />);
  await settle(scheduler);

  await act(async () => {
    navigationRef.navigate('Chat', { machine: machineKey, sessionId: 'agent-parent', projectId: 'project-atlas' });
  });
  await settle(scheduler);
  await swipeBack();
  await settle(scheduler);

  await act(async () => {
    link.setStatus({ kind: 'reconnecting', attempt: 1, lastError: { reason: 'unavailable', message: 'Drop' }, nextRetryAt: null });
    jest.advanceTimersByTime(16);
  });
  await act(async () => { jest.advanceTimersByTime(CONNECTING_SHOWN_AFTER_MS - 17); });
  expect(screen.getByTestId('scope-sync-spinner')).toBeOnTheScreen();
  expect(screen.queryByTestId('banner-overlay')).not.toBeOnTheScreen();

  await act(async () => { jest.advanceTimersByTime(1); });
  expect(screen.queryByTestId('scope-sync-spinner')).not.toBeOnTheScreen();
  const homePillTop = StyleSheet.flatten(screen.getByTestId('banner-overlay').props.style).top as number;

  await act(async () => {
    navigationRef.navigate('Chat', { machine: machineKey, sessionId: 'agent-parent', projectId: 'project-atlas' });
    jest.advanceTimersByTime(16);
  });
  expect(screen.queryByTestId('chat-sync-spinner')).not.toBeOnTheScreen();
  expect(StyleSheet.flatten(screen.getByTestId('banner-overlay').props.style).top).toBe(homePillTop);

  await act(async () => { jest.advanceTimersByTime(RECONNECT_GRACE_MS); });
  expect(screen.getByTestId('banner-card')).toBeOnTheScreen();
  expect(StyleSheet.flatten(screen.getByTestId('banner-overlay').props.style).top).toBe(homePillTop);
  await fireEvent(screen.getByTestId('banner-overlay'), 'layout', { nativeEvent: { layout: { x: 0, y: homePillTop, width: 374, height: 100 } } });
  const [, , { translateY }] = StyleSheet.flatten(screen.getByTestId('agent-bubbles').props.style).transform as [unknown, unknown, { translateY: number }];
  expect(translateY).toBe(homePillTop + 100 + 8);

  await swipeBack();
  await act(async () => { jest.advanceTimersByTime(16); });
  expect(StyleSheet.flatten(screen.getByTestId('banner-overlay').props.style).top).toBe(homePillTop);

  await act(async () => { link.setStatus(raw.status); raw.simulateReconnect(); });
  await settle(scheduler);
  await act(async () => { jest.advanceTimersByTime(CONNECTING_SHOWN_FOR_MS); });
  expect(screen.queryByTestId('banner-overlay')).not.toBeOnTheScreen();
  expect(screen.queryByTestId('scope-sync-spinner')).not.toBeOnTheScreen();
});
