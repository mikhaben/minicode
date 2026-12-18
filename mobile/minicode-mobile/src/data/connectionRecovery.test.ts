import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { serveMachines } from '../testing/machines';
import { disposeSessionIndexes, getSessionIndex } from './sessionIndex';
import { disposeSessionStore } from './sessionStore';

beforeEach(() => { jest.useFakeTimers(); });
afterEach(() => { disposeSessionIndexes(); disposeSessionStore(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });
async function flush(scheduler: ReturnType<typeof createManualScheduler>) {
  for (let step = 0; step < 8; step++) { scheduler.advance(0); await Promise.resolve(); await Promise.resolve(); }
  jest.advanceTimersByTime(16);
}

// Part 3 I1.4. Defect: an index reads the router's overall status, which is open while any machine
// is, so it calls a machine that is still connecting and shows its error instead of waiting for it.
test("an index waits for its own machine to open, whatever the other machines' status", async () => {
  const ready = createManualScheduler(), later = createManualScheduler();
  const atlas = createMockHost({ scenario: 'demo', scheduler: ready, environmentId: 'atlas' });
  const borealis = createMockHost({ scenario: 'demo', scheduler: later, environmentId: 'borealis' });
  await flush(ready);
  serveMachines({ atlas, borealis });
  const calls = jest.spyOn(borealis, 'call');
  const index = getSessionIndex('borealis');
  await flush(ready);
  expect(borealis.status.kind).toBe('connecting');
  expect(calls).not.toHaveBeenCalled();
  expect(index.getStatus()).toEqual({ loaded: false });
  await flush(later);
  expect(index.getStatus()).toEqual({ loaded: true });
  expect(index.getProjects().length).toBeGreaterThan(0);
});
