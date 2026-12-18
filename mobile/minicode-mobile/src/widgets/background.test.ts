import { backgroundTasks } from '../testing/backgroundTasks';
import { notificationsFake } from '../testing/notifications';
import { BACKGROUND_REFRESH_MS, WIDGET_PUSH_TASK, WIDGET_REFRESH_TASK, createWidgetRefresh, defineWidgetTasks, registerWidgetTasks } from './background';
import type { WidgetWriter } from './writer';

/** A writer over one machine whose connection the test opens; `live` is its index's answer on it. */
function fakeWriter() {
  const listeners = new Set<() => void>();
  const state = { welcome: { id: 'first' } as object | undefined, live: true, unreachable: false, writes: 0 };
  const writer: WidgetWriter = {
    connections: () => new Map(state.welcome ? [['machine', state.welcome]] : []),
    settled: before => state.unreachable || (state.welcome !== undefined && state.welcome !== before.get('machine') && state.live),
    subscribe: listener => { listeners.add(listener); return () => { listeners.delete(listener); }; },
    write: () => { state.writes++; },
  };
  const change = (next: Partial<typeof state>) => { Object.assign(state, next); for (const listener of [...listeners]) listener(); };
  return { writer, state, change, listeners };
}

function wakes(woke: boolean) {
  const calls = { wakes: 0, releases: 0 };
  return { calls, wake: () => { calls.wakes++; return { woke, release: () => { calls.releases++; } }; } };
}

/** Lets the refresh find its writer, which it looks up asynchronously, and start its run. */
const started = () => jest.advanceTimersByTimeAsync(0);

beforeEach(() => { jest.useFakeTimers(); });
afterEach(() => { jest.useRealTimers(); });

// Plan R4. Defects: the refresh writes the snapshot of the frozen connection at once, before the
// machine answered again, or never releases the connections it woke.
test('a woken refresh writes once the machine answered on its new connection, then releases', async () => {
  const f = fakeWriter(), w = wakes(true);
  const result = createWidgetRefresh({ writer: async () => f.writer, wake: w.wake })();
  await started();
  expect(f.state.writes).toBe(0);
  f.change({ welcome: undefined });
  f.change({ welcome: { id: 'second' }, live: false });
  expect(f.state.writes).toBe(0);
  f.change({ live: true });
  await expect(result).resolves.toBe('written');
  expect(f.state.writes).toBe(1);
  expect(w.calls).toEqual({ wakes: 1, releases: 1 });
  expect(f.listeners.size).toBe(0);
});

// Plan R4. Defect: a machine that never answers holds the run past the 30 s iOS gives it, so iOS
// kills the app before it writes anything.
test('a machine that never answers ends the run at the deadline with what is there', async () => {
  const f = fakeWriter(), w = wakes(true);
  const result = createWidgetRefresh({ writer: async () => f.writer, wake: w.wake })();
  await started();
  jest.advanceTimersByTime(BACKGROUND_REFRESH_MS - 1);
  expect(f.state.writes).toBe(0);
  jest.advanceTimersByTime(1);
  await expect(result).resolves.toBe('partial');
  expect(f.state.writes).toBe(1);
  expect(w.calls.releases).toBe(1);
});

// Plan R4. Defect: a push that lands while the connections are live waits for a new connection
// that never comes.
test('a refresh that woke nothing writes what the live connections hold at once', async () => {
  const f = fakeWriter(), w = wakes(false);
  await expect(createWidgetRefresh({ writer: async () => f.writer, wake: w.wake })()).resolves.toBe('written');
  expect(f.state.writes).toBe(1);
});

// Plan R4. Defects: a second push during a run wakes the connections again, or a run starts with no
// writer to write.
test('a refresh during a run shares it, and without a writer nothing wakes', async () => {
  const f = fakeWriter(), w = wakes(true);
  const refresh = createWidgetRefresh({ writer: async () => f.writer, wake: w.wake });
  const first = refresh(), second = refresh();
  expect(second).toBe(first);
  await started();
  f.change({ unreachable: true });
  await first;
  expect(w.calls.wakes).toBe(1);
  const none = wakes(true);
  await expect(createWidgetRefresh({ writer: async () => undefined, wake: none.wake })()).resolves.toBe('idle');
  expect(none.calls.wakes).toBe(0);
});

// Review finding (medium). Defect: iOS froze the app mid-run, and the next push shares that run,
// which never wakes the connections again and then writes what the frozen ones held.
test('a run that outlived its deadline ends, released, and the next one wakes again', async () => {
  const f = fakeWriter(), w = wakes(true);
  const refresh = createWidgetRefresh({ writer: async () => f.writer, wake: w.wake });
  const frozen = refresh();
  await started();
  jest.setSystemTime(Date.now() + BACKGROUND_REFRESH_MS);
  const next = refresh();
  expect(next).not.toBe(frozen);
  await expect(frozen).resolves.toBe('partial');
  expect(w.calls.releases).toBe(1);
  await started();
  expect(w.calls.wakes).toBe(2);
  f.change({ unreachable: true });
  await expect(next).resolves.toBe('written');
});

// Review finding (medium). Defect: a writer that never appears, as a Keychain read that hangs,
// holds the refresh past the time iOS gives it.
test('the deadline also bounds finding the writer', async () => {
  const w = wakes(true);
  const result = createWidgetRefresh({ writer: () => new Promise(() => {}), wake: w.wake })();
  jest.advanceTimersByTime(BACKGROUND_REFRESH_MS);
  await expect(result).resolves.toBe('idle');
  expect(w.calls.wakes).toBe(0);
});

// Plan R5. Defects: a task iOS runs isn't defined under the registered name, the push task isn't
// registered, or the periodic task is asked for where iOS restricts it.
test('both tasks are defined and registered, the periodic one only where iOS allows it', async () => {
  defineWidgetTasks();
  expect([...backgroundTasks.defined.keys()]).toEqual([WIDGET_PUSH_TASK, WIDGET_REFRESH_TASK]);
  await registerWidgetTasks();
  expect(notificationsFake.tasks).toEqual([WIDGET_PUSH_TASK]);
  expect(backgroundTasks.registered.get(WIDGET_REFRESH_TASK)).toEqual({ minimumInterval: 15 });
  backgroundTasks.reset();
  backgroundTasks.status = 1;
  await registerWidgetTasks();
  expect(backgroundTasks.registered.size).toBe(0);
});
