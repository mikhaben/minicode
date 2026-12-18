import { act, fireEvent, render, screen } from '@testing-library/react-native';
import { HostError, type HostDataSource, type HostStatus, type SubscriptionHandlers } from '@minicode/host';
import type { UsageResult } from '@minicode/protocol';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { disposeMachineData } from '../data/sourceData';
import { ContextSheet } from '../sheets/ContextSheet';
import { ChatHarness } from '../testing/chat';
import { counted, settle } from '../testing/home';
import { Composer, type ComposerSheets } from './Composer';
import { UsageLimitCard } from './UsageLimitCard';
import { serveDemo } from '../testing/machines';

const noSheets: ComposerSheets = { model: () => {}, effort: () => {}, access: async () => undefined, open: async () => undefined, objective: () => {} };
/** A queued message's sheet answering Remove. */
const removing: ComposerSheets = { ...noSheets, open: (async () => 'remove') as ComposerSheets['open'] };
const QUEUED = 'Then check keyboard navigation., actions';

function world(failMethod?: string, uncertain = false, applied = uncertain) {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  let fail = true;
  const recorded = counted(source, async (method, params, options) => {
    if (method === failMethod && fail) {
      fail = false;
      if (applied) await source.call(method, params, options);
      throw new HostError('Lost chat command', { uncertain });
    }
    return source.call(method, params, options);
  });
  let status: HostStatus | undefined;
  const listeners = new Set<(value: HostStatus) => void>();
  const host: HostDataSource = Object.assign(Object.create(recorded.host) as HostDataSource, {
    onStatus(listener: (value: HostStatus) => void) { listeners.add(listener); const off = source.onStatus(listener); return () => { listeners.delete(listener); off(); }; },
  });
  Object.defineProperty(host, 'status', { get: () => status ?? source.status });
  serveDemo(host);
  return { source, scheduler, ...recorded, status(value: HostStatus) { status = value; for (const listener of listeners) listener(value); } };
}

async function composer(f: ReturnType<typeof world>, sheets = noSheets) {
  await render(<ChatHarness sessionId="session-rich"><Composer editing={false} onEditDone={() => {}} onAccepted={() => {}} sheets={sheets} /></ChatHarness>);
  await settle(f.scheduler);
}

beforeEach(() => jest.useFakeTimers());
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

test('a queue resume with a lost receipt stays retryable after the queue starts', async () => {
  const f = world('sessions.queue.resume', true);
  await composer(f);
  await fireEvent.press(screen.getByRole('button', { name: 'Resume the queue' }));
  await settle(f.scheduler);
  expect(screen.getByText(/Queue resume delivery not confirmed/)).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Retry original command' }));
  await settle(f.scheduler);
  expect(f.called('sessions.queue.resume')).toHaveLength(2);
  expect(screen.queryByText(/Queue resume delivery not confirmed/)).not.toBeOnTheScreen();
});

test('removing the last queued message with a lost receipt keeps its original retry visible', async () => {
  const f = world('sessions.queue.remove', true);
  await composer(f, removing);
  await fireEvent.press(screen.getByRole('button', { name: QUEUED }));
  await settle(f.scheduler);
  expect(screen.queryByRole('button', { name: QUEUED })).not.toBeOnTheScreen();
  expect(screen.getByText(/Queue removal delivery not confirmed/)).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Retry original command' }));
  await settle(f.scheduler);
  expect(f.called('sessions.queue.remove')).toHaveLength(2);
  expect(screen.queryByText(/Queue removal delivery not confirmed/)).not.toBeOnTheScreen();
});

// Review F4#3. Defect: a queue removal refused because the message already left the queue stays
// above the composer for the rest of the run.
test('a refused queue removal leaves once the queue no longer holds that message', async () => {
  const f = world('sessions.queue.remove', false, true);
  await composer(f, removing);
  await fireEvent.press(screen.getByRole('button', { name: QUEUED }));
  await settle(f.scheduler);
  expect(screen.queryByRole('button', { name: QUEUED })).not.toBeOnTheScreen();
  expect(screen.queryByText('Lost chat command')).not.toBeOnTheScreen();
});

test('usage-limit refusals are visible instead of silently leaving the switch off', async () => {
  const f = world('sessions.usageLimit.update');
  await render(<ChatHarness sessionId="session-rich"><UsageLimitCard harness="claude" limit={{ resetsAt: 2000000000000, resumeAtReset: false }} /></ChatHarness>);
  await settle(f.scheduler);
  await fireEvent.press(screen.getByRole('switch'));
  await settle(f.scheduler);
  expect(screen.getByText('Lost chat command')).toBeOnTheScreen();
});

test('Compact delivery errors remain visible and can retry the original command', async () => {
  const f = world('sessions.compact', true);
  // The demo's session that reports its context, which Compact sits beside.
  await render(<ChatHarness sessionId="session-rich"><ContextSheet machineKey="mock-local" sessionId="session-rich" projectId="project-minicode" machineName="Demo" cwd="/Users/demo/code/minicode" onOpenAutomation={() => {}} onOpenSession={() => {}} data={new Promise(() => {})} resolve={() => {}} /></ChatHarness>);
  await settle(f.scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Compact' }));
  await settle(f.scheduler);
  expect(screen.getByText(/Compact request delivery not confirmed/)).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Retry original command' }));
  await settle(f.scheduler);
  expect(f.called('sessions.compact')).toHaveLength(2);
  expect(screen.queryByText(/Compact request delivery not confirmed/)).not.toBeOnTheScreen();
});

// Backend 541159f3: the machine reads usage and serves it on the login's `usage` topic. Defects: the
// sheet reads usage itself, loses the account's limits across a reconnect, or keeps showing the
// first report after the machine pushes a newer one.
test('account limits follow what the machine serves, across a reconnect and as it pushes, without a read of its own', async () => {
  const f = world();
  let push: ((result: UsageResult) => void) | undefined;
  const subscribe = f.host.subscribe.bind(f.host);
  f.host.subscribe = ((topic, params, handler, options) => {
    if (topic === 'usage') push = result => (handler as SubscriptionHandlers<'usage'>).event(result, 'pushed');
    return subscribe(topic, params, handler, options);
  }) as HostDataSource['subscribe'];
  await render(<ChatHarness sessionId="session-rich"><ContextSheet machineKey="mock-local" sessionId="session-rich" projectId="project-minicode" machineName="Demo" cwd="/Users/demo/code/minicode" onOpenAutomation={() => {}} onOpenSession={() => {}} data={new Promise(() => {})} resolve={() => {}} /></ChatHarness>);
  await settle(f.scheduler);
  const account = () => screen.getByLabelText(/^Account, /).props.accessibilityLabel as string;
  expect(account()).toMatch(/^Account, Personal, w:18% · resets in \d+d\d+h$/);
  await act(async () => f.status({ kind: 'reconnecting', attempt: 1, lastError: { reason: 'stopped', message: 'Offline' }, nextRetryAt: null }));
  expect(account()).toMatch(/^Account, Personal, w:18%/);
  await act(async () => f.status(f.source.status));
  await settle(f.scheduler);
  expect(account()).toMatch(/^Account, Personal, w:18%/);
  await act(async () => push?.({ kind: 'fetch', status: 'ok', usage: { resets: [], windows: [
    { kind: 'session', label: '5-hour', usedPercent: 61, observedAt: f.scheduler.now(), resetsAt: Date.now() + 90 * 60_000, windowMinutes: 300 },
    { kind: 'weekly', label: 'Weekly', usedPercent: 19, observedAt: f.scheduler.now(), resetsAt: Date.now() + 3 * 86_400_000, windowMinutes: 10_080 },
  ] } } as UsageResult));
  expect(account()).toMatch(/^Account, Personal, s:61% w:19% · resets in 1h(29|30)m$/);
  await act(async () => push?.({ kind: 'fetch', usage: { resets: [], windows: [
    { kind: 'session', label: '5-hour', usedPercent: 42, observedAt: f.scheduler.now() - 1, windowMinutes: 300 },
    { kind: 'weekly', label: 'Weekly', usedPercent: 18, observedAt: f.scheduler.now() - 1, windowMinutes: 10_080 },
  ] } }));
  expect(account()).toMatch(/^Account, Personal, s:61% w:19% · resets in 1h(29|30)m$/);
  expect(f.called('usage.get')).toEqual([]);
});
