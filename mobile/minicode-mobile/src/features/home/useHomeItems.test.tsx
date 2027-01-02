import 'expo';
import '../../app/runtime';
import { act, renderHook } from '@testing-library/react-native';
import { WORK_HOLD_MS } from '@minicode/core';
import type { SessionRow } from '@minicode/core';
import type { HomeItem, HomeRow, SessionIndex } from '../../data/sessionIndex';
import { useHomeItems } from './useHomeItems';

const empty = new Set<string>();
function row(id: string, machine = 'local', patch: Partial<SessionRow> = {}): HomeRow {
  return { kind: 'row', key: `${machine}\np:${id}`, machine, fresh: true, session: {
    id, projectId: 'p', cwd: '/tmp/p', harness: 'codex', model: 'gpt-5', runtimeMode: 'supervised',
    title: id, revision: 1, createdAt: patch.updatedAt ?? 100, updatedAt: 100, seenAt: 100, status: 'running',
    latestTurn: { runId: id, state: 'running' }, ...patch,
  } };
}
function fixture(initial: HomeRow[]) {
  let rows = initial;
  let version = 0;
  const indexes = [...new Set(initial.map(item => item.machine))].map(machineKey => ({
    machineKey, getRowItems: () => rows.filter(item => item.machine === machineKey), getFlatRows: () => rows.filter(item => item.machine === machineKey),
    getProjects: () => [{ id: 'p', cwd: '/tmp/p', name: 'Project' }], getVersion: () => version,
  } as unknown as SessionIndex));
  return { indexes, update(next: HomeRow[]) { rows = next; version++; } };
}
const ids = (items: readonly HomeItem[]) => items.flatMap(item => item.kind === 'row' ? [`${item.machine}:${item.session.id}`] : []);

beforeEach(() => jest.useFakeTimers({ now: 0 }));
afterEach(() => jest.useRealTimers());

// A token's updatedAt must not reshuffle two working Home rows on every index event.
test('rapid activity keeps positions and live row data', async () => {
  const a = row('a'); const b = row('b');
  const world = fixture([a, b]);
  const { result, rerender } = await renderHook(() => useHomeItems(world.indexes, 'priority', empty, '', {}, empty));
  world.update([a, { ...b, session: { ...b.session, updatedAt: 101 } }]);
  await rerender({});
  expect(ids(result.current)).toEqual(['local:a', 'local:b']);
  expect(result.current.find(item => item.kind === 'row' && item.session.id === 'b')).toMatchObject({ session: { updatedAt: 101 } });
  await act(async () => { jest.advanceTimersByTime(WORK_HOLD_MS * 2); });
  expect(ids(result.current)).toEqual(['local:a', 'local:b']);
});

test('a render that changes no list reads no row again, and a press reads none from the lists', async () => {
  let reads = 0;
  const rows = Array.from({ length: 300 }, (_, index) => {
    const item = row(`s${index}`, 'local', { status: 'idle' }), { createdAt } = item.session;
    return { ...item, session: Object.defineProperty({ ...item.session }, 'createdAt', { enumerable: true, get() { reads++; return createdAt; } }) };
  });
  const projects = [{ id: 'p', cwd: '/tmp/p', name: 'Project' }];
  const index = { machineKey: 'local', getRowItems: () => rows, getFlatRows: () => rows, getProjects: () => projects, getVersion: () => 0 } as unknown as SessionIndex;
  const { result, rerender } = await renderHook(({ paused }: { paused: boolean }) => useHomeItems([index], 'projects', empty, '', {}, empty, paused), { initialProps: { paused: false } });
  const before = result.current;
  expect(reads).toBeGreaterThanOrEqual(rows.length);
  reads = 0;
  await rerender({ paused: false });
  await rerender({ paused: true });
  await rerender({ paused: false });
  expect(reads).toBe(0);
  expect(result.current).toBe(before);
});

test('a working row keeps its place when it turns to background work', async () => {
  const a = row('a', 'local', { latestTurn: { runId: 'a', state: 'running', startedAt: 30 } });
  const b = row('b', 'local', { latestTurn: { runId: 'b', state: 'running', startedAt: 20 } });
  const world = fixture([a, b]);
  const { result, rerender } = await renderHook(() => useHomeItems(world.indexes, 'priority', empty, '', {}, empty));
  expect(ids(result.current)).toEqual(['local:a', 'local:b']);
  world.update([a, { ...b, session: { ...b.session, status: 'idle', backgroundTasks: 1, latestTurn: { runId: 'b', state: 'settled', startedAt: 20, endedAt: 40 } } }]);
  await rerender({});
  await act(async () => { jest.advanceTimersByTime(WORK_HOLD_MS * 2); });
  expect(ids(result.current)).toEqual(['local:a', 'local:b']);
});

test('a finished row holding its place keeps it when the next turn starts', async () => {
  const a = row('a', 'local', { latestTurn: { runId: 'a', state: 'running', startedAt: 30 } });
  const b = row('b', 'local', { latestTurn: { runId: 'b', state: 'running', startedAt: 20 } });
  const world = fixture([a, b]);
  const { result, rerender } = await renderHook(() => useHomeItems(world.indexes, 'priority', empty, '', {}, empty));
  world.update([a, { ...b, heldPlace: true, session: { ...b.session, status: 'idle', updatedAt: 40, latestTurn: { runId: 'b', state: 'settled', startedAt: 20, endedAt: 40 } } }]);
  await rerender({});
  await act(async () => { jest.advanceTimersByTime(WORK_HOLD_MS); });
  expect(ids(result.current)).toEqual(['local:a', 'local:b']);
  world.update([a, { ...b, session: { ...b.session, updatedAt: 50, latestTurn: { runId: 'b2', state: 'running', startedAt: 50 } } }]);
  await rerender({});
  await act(async () => { jest.advanceTimersByTime(WORK_HOLD_MS * 2); });
  expect(ids(result.current)).toEqual(['local:a', 'local:b']);
});

test('a message sent from a finished row still holding its place reads as Sending', async () => {
  const held: HomeRow = { ...settled('a', 'local', 200, 100), heldPlace: true };
  const world = fixture([held]);
  const sending = new Map([['local\na', Infinity]]);
  const { result } = await renderHook(() => useHomeItems(world.indexes, 'priority', empty, '', {}, empty, false, sending));
  expect(result.current).toEqual([expect.objectContaining({ status: 'sending' })]);
});

test('accepted user input moves an old Sending row to the front of Working', async () => {
  const peer = row('peer', 'local', { updatedAt: 500 });
  const older = settled('older', 'local', 200, 200);
  const world = fixture([peer, older]);
  const { result, rerender } = await renderHook(() => useHomeItems(world.indexes, 'priority', empty, '', {}, empty));
  world.update([peer, { ...older, session: { ...older.session, sending: true } }]);
  await rerender({});
  await act(async () => { jest.advanceTimersByTime(WORK_HOLD_MS); });
  expect(ids(result.current)).toEqual(['local:peer', 'local:older']);
  world.update([peer, row('older', 'local', {
    createdAt: 200, latestTurn: { runId: 'continued', state: 'running', startedAt: 600, lastUserInputAt: 600 },
  })]);
  await rerender({});
  expect(ids(result.current)).toEqual(['local:older', 'local:peer']);
});

test('a press holds Working order through newer input while live rows and pins update', async () => {
  const a = row('a', 'local', { updatedAt: 300 });
  const b = row('b', 'local', { updatedAt: 200 });
  const c = settled('c', 'local', 100, 100);
  const pinned = { ...c, session: { ...c.session, pinned: true } };
  const world = fixture([a, b, c]);
  let pressed = false;
  const { result, rerender } = await renderHook(() => useHomeItems(world.indexes, 'priority', empty, '', {}, empty, pressed));
  expect(ids(result.current)).toEqual(['local:a', 'local:b', 'local:c']);
  pressed = true;
  world.update([a, row('b', 'local', {
    createdAt: 200, updatedAt: 500, title: 'new title', latestTurn: { runId: 'b', state: 'running', lastUserInputAt: 500 },
  }), pinned]);
  await rerender({});
  expect(result.current.find(item => item.kind === 'row' && item.session.id === 'b')).toMatchObject({ session: { title: 'new title' } });
  const duringPress = ids(result.current);
  world.update([a, row('b', 'local', {
    createdAt: 200, updatedAt: 600, latestTurn: { runId: 'woke', state: 'running', startedAt: 600 },
  }), pinned]);
  await rerender({});
  const afterWake = ids(result.current);
  pressed = false;
  await rerender({});
  expect([duringPress, afterWake, ids(result.current)]).toEqual([
    ['local:c', 'local:a', 'local:b'],
    ['local:c', 'local:a', 'local:b'],
    ['local:c', 'local:b', 'local:a'],
  ]);
});

// A status transition moves groups only at the hold deadline, never delaying row status or requests.
test('coalesces continuous transitions without starving and pauses through a touch', async () => {
  const a = row('a'); const b = row('b');
  const world = fixture([a, b]);
  let paused = false;
  const { result, rerender } = await renderHook(() => useHomeItems(world.indexes, 'priority', empty, '', {}, empty, paused));
  const change = async (needsInput: boolean) => {
    world.update([a, { ...b, session: { ...b.session, needsInput, status: needsInput ? 'idle' : 'running' } }]);
    await rerender({});
  };
  await change(true);
  expect(ids(result.current)).toEqual(['local:a', 'local:b']);
  expect(result.current.find(item => item.kind === 'row' && item.session.id === 'b')).toMatchObject({ session: { needsInput: true } });
  await act(async () => { jest.advanceTimersByTime(WORK_HOLD_MS / 2); });
  await change(false);
  await change(true);
  await act(async () => { jest.advanceTimersByTime(WORK_HOLD_MS / 2); });
  expect(ids(result.current)).toEqual(['local:b', 'local:a']);
  paused = true;
  await rerender({});
  await change(false);
  world.update([{ ...a, session: { ...a.session, needsInput: true } }, b]);
  await rerender({});
  await act(async () => { jest.advanceTimersByTime(WORK_HOLD_MS * 2); });
  expect(ids(result.current)).toEqual(['local:b', 'local:a']);
  paused = false;
  await rerender({});
  expect(ids(result.current)).toEqual(['local:a', 'local:b']);
});

// Held positions must not hide additions, retain removals, merge remote ids, or delay a search/filter.
test('search, pinning, membership and remote routing remain immediate during a hold', async () => {
  const a = row('same'); const remote = row('same', 'remote');
  const world = fixture([a, remote]);
  let query = ''; let scope: { machine?: string } = {};
  const { result, rerender } = await renderHook(() => useHomeItems(world.indexes, 'priority', empty, query, scope, empty, true));
  expect(ids(result.current)).toEqual(['local:same', 'remote:same']);
  const added = row('added', 'remote', { pinned: true });
  world.update([a, added]);
  await rerender({});
  expect(ids(result.current)).toEqual(['remote:added', 'local:same']);
  scope = { machine: 'local' };
  await rerender({});
  expect(ids(result.current)).toEqual(['remote:added', 'local:same']);
  query = 'notfound';
  await rerender({});
  expect(result.current).toEqual([]);
  query = 'same';
  await rerender({});
  expect(ids(result.current)).toEqual(['local:same']);
});

test('equal raw session ids on different machines hold and enter priority groups independently', async () => {
  const local = row('same', 'local', { updatedAt: 101 });
  const remote = row('same', 'remote', { updatedAt: 100 });
  const world = fixture([local, remote]);
  const { result, rerender } = await renderHook(() => useHomeItems(world.indexes, 'priority', empty, '', {}, empty));
  world.update([local, { ...remote, session: { ...remote.session, needsInput: true } }]);
  await rerender({});
  expect(ids(result.current)).toEqual(['local:same', 'remote:same']);
  expect(result.current.find(item => item.kind === 'row' && item.machine === 'remote')).toMatchObject({ session: { needsInput: true } });
  await act(async () => { jest.advanceTimersByTime(WORK_HOLD_MS); });
  expect(ids(result.current)).toEqual(['remote:same', 'local:same']);
  world.update([{ ...local, session: { ...local.session, needsInput: true } }, remote]);
  await rerender({});
  expect(ids(result.current)).toEqual(['remote:same', 'local:same']);
  await act(async () => { jest.advanceTimersByTime(WORK_HOLD_MS); });
  expect(ids(result.current)).toEqual(['local:same', 'remote:same']);
});

test.each(['pending', 'settling'] as const)('unmount cancels the %s placement timer and a new Home starts from live values', async phase => {
  const a = row('a'); const b = row('b');
  const world = fixture([a, b]);
  const view = await renderHook(() => useHomeItems(world.indexes, 'priority', empty, '', {}, empty));
  world.update([a, { ...b, session: { ...b.session, needsInput: true } }]);
  await view.rerender({});
  if (phase === 'settling') await act(async () => { jest.advanceTimersByTime(WORK_HOLD_MS); });
  jest.runAllTicks();
  expect(jest.getTimerCount()).toBeGreaterThan(0);
  await view.unmount();
  // Fake-timer counts include React's queued microtasks as well as placement timeouts.
  jest.runAllTicks();
  expect(jest.getTimerCount()).toBe(0);
  const next = await renderHook(() => useHomeItems(world.indexes, 'priority', empty, '', {}, empty));
  expect(ids(next.result.current)).toEqual(['local:b', 'local:a']);
});

const settled = (id: string, machine: string, endedAt: number, seenAt: number): HomeRow =>
  row(id, machine, { status: 'idle', updatedAt: endedAt, seenAt, latestTurn: { runId: id, state: 'settled', startedAt: 1, endedAt } });

test('reading a finished session leaves it in place below working sessions', async () => {
  const working = row('working', 'local', { updatedAt: 500 });
  const done = settled('done', 'remote', 300, 0);
  const older = settled('older', 'local', 200, 200);
  const world = fixture([older, done, working]);
  const { result, rerender } = await renderHook(() => useHomeItems(world.indexes, 'priority', empty, '', {}, empty));
  expect(ids(result.current)).toEqual(['local:working', 'remote:done', 'local:older']);
  world.update([older, { ...done, session: { ...done.session, seenAt: 400 } }, working]);
  await rerender({});
  await act(async () => { jest.advanceTimersByTime(WORK_HOLD_MS * 2); });
  expect(ids(result.current)).toEqual(['local:working', 'remote:done', 'local:older']);
});

test('a session that just finished goes first in Idle and the earlier unread one stays second', async () => {
  const earlier = settled('earlier', 'local', 300, 0);
  const world = fixture([earlier, row('next', 'local', { updatedAt: 400 })]);
  const { result, rerender } = await renderHook(() => useHomeItems(world.indexes, 'priority', empty, '', {}, empty));
  world.update([earlier, settled('next', 'local', 600, 0)]);
  await rerender({});
  await act(async () => { jest.advanceTimersByTime(WORK_HOLD_MS * 2); });
  expect(ids(result.current)).toEqual(['local:next', 'local:earlier']);
});

// Hidden machines must share the same hold, rather than starting a fresh order when revealed.
test('holds working-to-idle placement for hidden rows and starts an empty feed in recency order', async () => {
  const a = row('a', 'local', { updatedAt: 101 }); const b = row('b', 'remote', { updatedAt: 102 });
  const world = fixture([a, b]);
  world.update([]);
  let scope: { machine?: string } = { machine: 'local' };
  const { result, rerender } = await renderHook(() => useHomeItems(world.indexes, 'priority', empty, '', scope, empty));
  expect(result.current).toEqual([]);
  world.update([a, b]);
  await rerender({});
  scope = {};
  await rerender({});
  expect(ids(result.current)).toEqual(['remote:b', 'local:a']);
  scope = { machine: 'local' };
  await rerender({});
  world.update([a, { ...b, session: { ...b.session, status: 'idle', seenAt: 200, latestTurn: { runId: 'b', state: 'settled' } } }]);
  await rerender({});
  scope = {};
  await rerender({});
  expect(ids(result.current)).toEqual(['remote:b', 'local:a']);
  expect(result.current.find(item => item.kind === 'row' && item.session.id === 'b')).toMatchObject({ session: { status: 'idle' } });
  await act(async () => { jest.advanceTimersByTime(WORK_HOLD_MS); });
  expect(ids(result.current)).toEqual(['local:a', 'remote:b']);
  expect(result.current.every(item => item.kind === 'row')).toBe(true);
});

// Project mode must use the same machine-qualified placement history as Priority, before filtering.
test.each(['projects', 'priority'] as const)('%s preserves groups through activity, arrivals, search, collapse and view switches', async initialView => {
  const a = row('same', 'local', { updatedAt: 20, pinned: true });
  const b = row('same', 'remote', { updatedAt: 10, pinned: true });
  const idle = row('idle', 'local', { status: 'idle', seenAt: 100, latestTurn: { runId: 'idle', state: 'settled' } });
  const world = fixture([a, b, idle]);
  let view: 'projects' | 'priority' = initialView;
  let query = ''; let collapsed = empty;
  const { result, rerender } = await renderHook(() => useHomeItems(world.indexes, view, collapsed, query, {}, empty));
  expect(ids(result.current)).toEqual(['local:same', 'remote:same', 'local:idle']);
  world.update([a, { ...b, session: { ...b.session, updatedAt: 1000, backgroundTasks: 2 } }, idle]);
  await rerender({});
  await act(async () => { jest.advanceTimersByTime(WORK_HOLD_MS * 2); });
  expect(ids(result.current)).toEqual(['local:same', 'remote:same', 'local:idle']);
  expect(result.current.find(item => item.kind === 'row' && item.machine === 'remote')).toMatchObject({ session: { updatedAt: 1000, backgroundTasks: 2 } });
  query = 'idle'; collapsed = new Set(['pinned']);
  await rerender({});
  const c = row('c', 'remote', { updatedAt: 0, pinned: true });
  const d = row('d', 'local', { updatedAt: 0, pinned: true });
  world.update([a, b, idle, d, c]);
  await rerender({});
  view = view === 'priority' ? 'projects' : 'priority';
  query = ''; collapsed = empty;
  await rerender({});
  expect(ids(result.current)).toEqual(['local:same', 'remote:same', 'local:d', 'remote:c', 'local:idle']);
  world.update([a, b, { ...idle, session: { ...idle.session, status: 'running', pinned: true } }, d, c]);
  await rerender({});
  await act(async () => { jest.advanceTimersByTime(WORK_HOLD_MS); });
  expect(ids(result.current)).toEqual(['local:idle', 'local:same', 'remote:same', 'local:d', 'remote:c']);
});

test.each(['projects', 'priority'] as const)('%s ranks attention, then working, then idle with unread done among it, inside and outside Pinned', async view => {
  const sessions = [
    row('idle', 'local', { status: 'idle', latestTurn: { runId: 'idle', state: 'settled' }, updatedAt: 100, seenAt: 100 }),
    row('working', 'local', { status: 'idle', backgroundTasks: 2, latestTurn: { runId: 'old', state: 'settled' }, seenAt: 0 }),
    row('done', 'local', { status: 'idle', latestTurn: { runId: 'done', state: 'settled' }, seenAt: 0 }),
    row('needs', 'local', { needsInput: true }),
  ].flatMap(item => [item, { ...item, key: `local\np:pin-${item.session.id}`, session: { ...item.session, id: `pin-${item.session.id}`, pinned: true } }]);
  const world = fixture(sessions);
  const { result } = await renderHook(() => useHomeItems(world.indexes, view, empty, '', {}, empty));
  expect(ids(result.current)).toEqual([
    'local:pin-needs', 'local:pin-working', 'local:pin-done', 'local:pin-idle',
    'local:needs', 'local:working', 'local:done', 'local:idle',
  ]);
});

// Attention is one logical group, not a recency-sorted needs/failed pair of subgroups.
test.each(['projects', 'priority'] as const)('%s puts new attention first and does not reorder needs/failed members', async view => {
  const failed = row('failed', 'local', { status: 'idle', latestTurn: { runId: 'failed', state: 'failed' }, updatedAt: 20 });
  const needs = row('needs', 'local', { needsInput: true, updatedAt: 10 });
  const world = fixture([failed, needs]);
  const { result, rerender } = await renderHook(() => useHomeItems(world.indexes, view, empty, '', {}, empty));
  const before = ids(result.current);
  world.update([{ ...failed, session: { ...failed.session, needsInput: true } }, { ...needs, session: { ...needs.session, updatedAt: 1000 } }]);
  await rerender({});
  await act(async () => { jest.advanceTimersByTime(WORK_HOLD_MS); });
  expect(ids(result.current)).toEqual(before);
  world.update([failed, needs, row('new', 'local', { needsInput: true, updatedAt: 2000 })]);
  await rerender({});
  expect(ids(result.current)).toEqual(['local:new', ...before]);
});
