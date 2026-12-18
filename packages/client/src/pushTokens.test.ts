import { expect, it, vi } from 'vitest';
import type { HostStatus } from '@minicode/host';
import { createPushOverview, reconcilePush, type PushTarget, type PushWant } from './pushTokens';
import type { MachineAccess } from './types';

const want = (token: string): PushWant => ({ token, alerts: { attention: true, finished: true, automations: true } });
const OPEN = { kind: 'open' } as HostStatus, DOWN = { kind: 'reconnecting' } as HostStatus;
type Pending = { method: string; params: unknown; env?: string; resolve(value?: unknown): void; reject(error: Error): void; signal?: AbortSignal };
/** Machines whose status a test sets and calls a test answers. */
function world(open: readonly string[] = ['a']) {
  const statuses = new Map(open.map(id => [id, OPEN])), watchers = new Map<string, Set<(status: HostStatus) => void>>();
  const topics = new Map<string, { snapshot(value: never, cursor: string): void; event(value: never, cursor: string): void }>();
  const calls: Pending[] = [];
  const machines = {
    status: env => statuses.get(env) ?? DOWN,
    subscribeStatus(env, fn) { const set = watchers.get(env) ?? new Set(); watchers.set(env, set); set.add(fn); return () => { set.delete(fn); }; },
    subscribe(_topic, _params, handlers, env) { topics.set(env, handlers as never); return { close() { topics.delete(env); }, restart() {} }; },
  } as MachineAccess;
  const host = { call: vi.fn((method: string, params: unknown, options?: { env?: string; signal?: AbortSignal }) => new Promise((resolve, reject) => { calls.push({ method, params, env: options?.env, resolve, reject, signal: options?.signal }); })) } as never;
  const settle = async () => { await Promise.resolve(); await Promise.resolve(); await Promise.resolve(); };
  return { machines, host, calls, topics, settle, setStatus(env: string, status: HostStatus) { statuses.set(env, status); for (const fn of watchers.get(env) ?? []) fn(status); } };
}
const targets = (...ids: string[]): (() => readonly PushTarget[]) => () => ids.map(environmentId => ({ environmentId, name: environmentId }));

// Plan 3.1. Defect: an open machine is never told, or a machine that opens later misses the token until the next change.
it('an open machine gets the token and a machine that opens later gets it then', async () => {
  const w = world(['a']), r = reconcilePush(w.host, w.machines, targets('a', 'b'), () => want('T'));
  r.sync();
  expect(w.calls.map(call => [call.method, call.params, call.env])).toEqual([['push.register', want('T'), 'a']]);
  w.calls[0].resolve({}); await w.settle();
  w.setStatus('b', OPEN); await w.settle();
  expect(w.calls.slice(1).map(call => [call.method, call.env])).toEqual([['push.register', 'b']]);
  r.dispose();
});

// Plan 3.1. Defect: a reinstall with the pairing surviving keeps a dead row, because off sends nothing.
it('a machine that opens with the switch off gets push.unregister', async () => {
  const w = world([]), r = reconcilePush(w.host, w.machines, targets('a'), () => null);
  r.sync();
  expect(w.calls).toHaveLength(0);
  w.setStatus('a', OPEN); await w.settle();
  expect(w.calls.map(call => call.method)).toEqual(['push.unregister']);
  r.dispose();
});

// Stated by this design's `undefined`. Defect: a launch without network unregisters a phone whose token just hasn't come back.
it('a want not known yet sends nothing', async () => {
  let wanted: PushWant | undefined;
  const w = world(['a']), r = reconcilePush(w.host, w.machines, targets('a'), () => wanted);
  r.sync(); await w.settle();
  expect(w.calls).toHaveLength(0);
  wanted = want('T'); r.sync();
  expect(w.calls.map(call => call.method)).toEqual(['push.register']);
  r.dispose();
});

// Plan 3.1. Defect: a stale call overwrites a newer want, or calls to one machine overlap and land out of order.
it('on, off, on within one in-flight call ends registered, one call at a time', async () => {
  let wanted: PushWant | null = want('T');
  const w = world(['a']), r = reconcilePush(w.host, w.machines, targets('a'), () => wanted);
  r.sync();
  wanted = null; r.sync();
  wanted = want('T2'); r.sync();
  expect(w.calls).toHaveLength(1);
  w.calls[0].resolve({}); await w.settle();
  expect(w.calls[1]).toMatchObject({ method: 'push.register', params: want('T2') });
  w.calls[1].resolve({}); await w.settle();
  expect(w.calls).toHaveLength(2);
  r.dispose();
});

// Plan 3.1, R10. Defect: a refusing machine stays silent, its failure outlives the fix, or a dropped socket reads as a refusal.
it('a refused machine appears in failures until it accepts', async () => {
  const w = world(['a', 'b']), r = reconcilePush(w.host, w.machines, targets('a', 'b'), () => want('T'));
  const changed = vi.fn(); r.subscribe(changed);
  r.sync();
  w.calls[0].reject(new Error('method not found')); w.calls[1].resolve({}); await w.settle();
  expect(r.failures()).toEqual([{ environmentId: 'a', message: 'method not found' }]);
  expect(changed).toHaveBeenCalledTimes(1);
  r.sync(); w.calls[2].resolve({}); await w.settle();
  w.calls[3]?.resolve({}); await w.settle();
  expect(r.failures()).toEqual([]);
  r.sync();
  const last = w.calls.at(-2)!;
  w.setStatus('a', DOWN); last.reject(new Error('connection lost')); await w.settle();
  expect(r.failures()).toEqual([]);
  r.dispose();
});

// Plan 3.1. Defect: a machine that never answers holds its slot forever and blocks the next want.
it("a machine that doesn't answer in 12 s fails and frees its slot", async () => {
  vi.useFakeTimers();
  try {
    const w = world(['a']), r = reconcilePush(w.host, w.machines, targets('a'), () => want('T'));
    r.sync();
    w.calls[0].signal!.addEventListener('abort', () => w.calls[0].reject(new Error('aborted')));
    await vi.advanceTimersByTimeAsync(12_000);
    expect(r.failures()).toEqual([{ environmentId: 'a', message: 'didn’t answer' }]);
    r.sync();
    expect(w.calls).toHaveLength(2);
    r.dispose();
  } finally { vi.useRealTimers(); }
});

// Plan 3.4. Defect: the switch writes to another machine, stays changed after a refusal, or a status answer holds a token.
it('the overview writes the machine it names and puts a refused value back', async () => {
  const w = world(['a', 'b']), overview = createPushOverview(w.host, w.machines, targets('a', 'b'));
  overview.sync(); await w.settle();
  w.topics.get('a')!.snapshot({ revision: 1, settings: { 'notifications.push': true } } as never, '1');
  w.topics.get('b')!.snapshot({ revision: 1, settings: {} } as never, '1');
  expect(overview.getSnapshot()).toMatchObject({ a: { on: true }, b: { on: true } });
  const write = overview.setOn('b', false);
  expect(overview.getSnapshot()).toMatchObject({ a: { on: true }, b: { on: false } });
  const sent = w.calls.find(call => call.method === 'settings.set')!;
  expect(sent).toMatchObject({ env: 'b', params: { key: 'notifications.push', value: false } });
  sent.reject(new Error('read only')); await write;
  expect(overview.getSnapshot().b).toMatchObject({ on: true, problem: 'Couldn’t change phone alerts: read only' });
  overview.dispose();
});

// Plan 3.4. Defect: a machine's phones never reach the screen, or a reconnect leaves them stale.
it('the overview reads phones on open and when a machine comes back', async () => {
  const w = world(['a']), overview = createPushOverview(w.host, w.machines, targets('a'));
  overview.sync();
  const first = w.calls.find(call => call.method === 'push.status')!;
  first.resolve({ phones: [{ deviceId: 'd', app: 'minicode', name: 'iPhone', updatedAt: 1, lastError: 'InvalidCredentials' }] }); await w.settle();
  expect(overview.getSnapshot().a?.phones?.[0]).toMatchObject({ name: 'iPhone', lastError: 'InvalidCredentials' });
  w.setStatus('a', DOWN); w.setStatus('a', OPEN);
  expect(w.calls.filter(call => call.method === 'push.status')).toHaveLength(2);
  overview.dispose();
});
