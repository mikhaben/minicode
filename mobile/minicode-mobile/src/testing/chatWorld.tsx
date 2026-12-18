import { act, render } from '@testing-library/react-native';
import type { HostDataSource, HostStatus, Subscription, SubscriptionHandlers } from '@minicode/host';
import { createManualScheduler, createMockHost, type ScenarioName } from '@minicode/host/mock';
import type { HostSession, SessionSync } from '@minicode/protocol';
import App from '../../App';
import { navigationRef } from '../app/AppNavigator';
import { DEMO } from './chat';
import { counted, settle, showWholeTranscript } from './home';
import { serveDemo } from './machines';


/** What a phone without a network sees: dials that keep failing. */
const UNREACHABLE: HostStatus = { kind: 'reconnecting', attempt: 1, lastError: { reason: 'unavailable', message: 'Could not reach the host' }, nextRetryAt: null };

/**
 * The whole app on the demo daemon, recording calls and subscriptions. Sessions in `served` are
 * not the mock's: the test serves their `session` topic itself and pushes deltas or snapshots to
 * them. `offline()` fails the host status; `unreachable` launches with every dial failing, as
 * without a network, `drop()` loses the connection that way, and `online()` lets the daemon answer
 * again. `scenario` picks another mock world than the demo, such as `agents`.
 */
export async function launchChat(served: Record<string, () => HostSession> = {}, options: { unreachable?: boolean; scenario?: ScenarioName; workspace?: string } = {}) {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: options.scenario ?? 'demo', scheduler, workspace: options.workspace });
  const recorded = counted(source);
  // Every subscription to a served session gets what the test sends.
  const handlers = new Map<string, Set<SubscriptionHandlers<'session'>>>();
  let status: HostStatus | undefined = options.unreachable ? UNREACHABLE : undefined;
  const statusListeners = new Set<(status: HostStatus) => void>();
  // Like a connector that isn't open, an unreachable machine holds calls and subscriptions until it answers again.
  let held: (() => void)[] = [];
  const kept = new Set<Subscription>();
  const reachable = () => status !== UNREACHABLE;
  const host: HostDataSource = Object.assign(Object.create(recorded.host) as HostDataSource, {
    subscribe: ((topic, params, handler, options) => {
      const id = (params as { sessionId?: string }).sessionId;
      const make = topic === 'session' && id !== undefined ? served[id] : undefined;
      if (make && id !== undefined) {
        const own = handler as SubscriptionHandlers<'session'>;
        const set = handlers.get(id) ?? new Set();
        handlers.set(id, set.add(own));
        queueMicrotask(() => { if (set.has(own)) own.snapshot({ kind: 'snapshot', value: make() }, '1'); });
        return { close() { set.delete(own); }, restart() {}, input() {} };
      }
      if (reachable()) {
        const real = recorded.host.subscribe(topic, params, handler, options);
        kept.add(real);
        return { close() { kept.delete(real); real.close(); }, restart() { real.restart(); }, input(bytes, input) { real.input(bytes, input); } };
      }
      let real: Subscription | undefined, closed = false;
      held.push(() => { if (!closed) real = recorded.host.subscribe(topic, params, handler, options); });
      return { close() { closed = true; real?.close(); }, restart() { real?.restart(); }, input(bytes, input) { real?.input(bytes, input); } };
    }) as HostDataSource['subscribe'],
    call: ((method, params, callOptions) => reachable() ? recorded.host.call(method, params, callOptions)
      : new Promise((resolve, reject) => { held.push(() => { recorded.host.call(method, params, callOptions).then(resolve, reject); }); })) as HostDataSource['call'],
    onStatus: (listener: (status: HostStatus) => void) => {
      statusListeners.add(listener);
      // While the test holds the status, the mock's own changes stay unseen.
      const off = source.onStatus(value => { if (status === undefined) listener(value); });
      return () => { statusListeners.delete(listener); off(); };
    },
  });
  Object.defineProperty(host, 'status', { get: () => status ?? source.status });
  serveDemo(host);
  await render(<App />);
  await settle(scheduler);
  const first = Object.keys(served)[0] ?? '';
  return {
    scheduler, source, ...recorded,
    deliver(sync: SessionSync, cursor: string, sessionId = first) { for (const handler of [...handlers.get(sessionId) ?? []]) handler.event(sync, cursor); },
    resnapshot(value: HostSession, cursor: string, sessionId = first) { for (const handler of [...handlers.get(sessionId) ?? []]) handler.snapshot({ kind: 'snapshot', value }, cursor); },
    offline() { status = { kind: 'failed', reason: 'stopped', message: 'Offline' }; for (const listener of statusListeners) listener(status); },
    /** The connection drops and every redial fails, as when the network goes. */
    drop() { status = UNREACHABLE; for (const listener of statusListeners) listener(status); },
    reconnect() {
      this.online();
      for (const subscription of [...kept]) subscription.restart();
    },
    online() {
      status = undefined;
      for (const listener of statusListeners) listener(source.status);
      const waiting = held;
      held = [];
      for (const open of waiting) open();
    },
    async openChat(sessionId: string, projectId = 'project-minicode') {
      await act(async () => { navigationRef.navigate('Chat', { machine: DEMO, sessionId, projectId }); });
      await settle(scheduler);
      await showWholeTranscript();
    },
  };
}
export type ChatWorld = Awaited<ReturnType<typeof launchChat>>;
