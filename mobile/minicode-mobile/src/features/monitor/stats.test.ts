import 'expo';
import '../../app/runtime';
import { act, renderHook } from '@testing-library/react-native';
import type { HostDataSource } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { useMachineStats } from './stats';
import { MOCK_MACHINE, serveDemo } from '../../testing/machines';

function fixture() {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  scheduler.advance(0);
  let opened = 0, active = 0;
  let fail: false | 'not_found' | 'failed' = false;
  serveDemo(Object.assign(Object.create(source) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => {
      if (topic === 'monitor.stats') { opened++; active++; }
      let closed = false;
      const subscription = topic === 'monitor.stats' && fail ? (() => {
        const reason = fail;
        const cancel = scheduler.setTimeout(() => {
          if (reason === 'failed') handlers.error?.({ code: 'internal', message: 'sample failed', retryable: false, uncertain: false });
          closed = true; active--;
          handlers.end?.(reason);
        }, 0);
        return { close: cancel, restart() {}, input() {} };
      })() : source.subscribe(topic, params, handlers, options);
      const close = () => { if (!closed) { closed = true; if (topic === 'monitor.stats') active--; } subscription.close(); };
      return { ...subscription, close };
    }) as HostDataSource['subscribe'],
  }));
  return { source, scheduler, get opened() { return opened; }, get active() { return active; }, refuse(value: boolean | 'not_found' | 'failed') { fail = value === true ? 'failed' : value; } };
}
async function advance(f: ReturnType<typeof fixture>, ms: number) { await act(async () => f.scheduler.advance(ms)); }

test('two components share a reading/live subscription and the last unmount closes it', async () => {
  const f = fixture();
  const first = await renderHook(() => useMachineStats(MOCK_MACHINE));
  const second = await renderHook(() => useMachineStats(MOCK_MACHINE));
  await advance(f, 0); expect(first.result.current.state.kind).toBe('reading');
  await advance(f, 200); expect(first.result.current.state).toMatchObject({ kind: 'live', cpu: [24] });
  expect(second.result.current.state).toBe(first.result.current.state);
  expect(f.opened).toBe(1); expect(f.active).toBe(1);
  await first.unmount(); expect(f.active).toBe(1);
  await second.unmount(); expect(f.active).toBe(0);
});
test('host drop is offline until reconnect delivers a fresh sample', async () => {
  const f = fixture(), hook = await renderHook(() => useMachineStats(MOCK_MACHINE));
  await advance(f, 200); expect(hook.result.current.state.kind).toBe('live');
  await act(async () => f.source.simulateReconnect());
  expect(hook.result.current.state.kind).toBe('offline');
  await advance(f, 0); expect(hook.result.current.state.kind).toBe('offline');
  await advance(f, 200); expect(hook.result.current.state).toMatchObject({ kind: 'live', cpu: [24] });
  await hook.unmount();
});
test('Retry disposes the failed wrapper and opens a fresh live subscription', async () => {
  const f = fixture(); f.refuse(true);
  const hook = await renderHook(() => useMachineStats(MOCK_MACHINE));
  await advance(f, 0); expect(hook.result.current.state).toEqual({ kind: 'error', message: 'sample failed' });
  f.refuse(false); await act(async () => hook.result.current.retry());
  expect(f.opened).toBe(2); expect(f.active).toBe(1);
  await advance(f, 200); expect(hook.result.current.state).toMatchObject({ kind: 'live', cpu: [24] });
  await hook.unmount();
});
// Defect: a monitor that ended (an old daemon, a failed sample) stays ended after its machine
// reconnects, or reopens twice.
test.each(['not_found', 'failed'] as const)('reopens a monitor ended with %s when its machine returns', async reason => {
  const f = fixture(); f.refuse(reason);
  const hook = await renderHook(() => useMachineStats(MOCK_MACHINE));
  await advance(f, 0);
  expect(hook.result.current.state.kind).toBe('error');
  f.refuse(false);
  await act(async () => f.source.simulateReconnect());
  expect(hook.result.current.state.kind).toBe('offline');
  await advance(f, 0);
  expect(f.opened).toBe(2); expect(f.active).toBe(1);
  await advance(f, 200); expect(hook.result.current.state).toMatchObject({ kind: 'live', cpu: [24] });
  await hook.unmount(); expect(f.active).toBe(0);
});
