import { act, render } from '@testing-library/react-native';
import { AppState } from 'react-native';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { CONNECTING_SHOWN_AFTER_MS, RECONNECT_GRACE_MS, createConnectionGrace, type ConnectionGrace } from '@minicode/core';
import type { HostSession, MinibotProfile } from '@minicode/protocol';
import { createLiveRuntime, refKey, type MachineList } from './source';
import { LiveApp } from '../live/LiveApp';
import type { DiskCaches } from '@minicode/platform-native';
import { valueKey, type SavedDraft } from '@minicode/client';
import type { SavedMachine } from './preferences';
import { transcriptIndexName, type TranscriptFiles } from './transcripts';
import { memoryTranscripts, type SeededTranscript } from '../testing/transcripts';

const ref = { environmentId: 'a', sessionId: 'saved' };
const graces: ConnectionGrace[] = [];
const copy: HostSession = { app: 'minicode', projectId: 'project', createdAt: 1, updatedAt: 2, revision: 3, status: 'running', runId: 'old-run', session: {
  id: 'saved', cwd: '/synthetic', title: 'Saved conversation', harness: 'claude', model: 'claude:sonnet-5', modelSettings: {}, runtimeMode: 'supervised', busy: true,
  blocks: [{ id: 'user', role: 'user', text: 'Saved question', turn: { runId: 'old-run', state: 'running' } }, { id: 'answer', role: 'assistant', text: 'Saved answer', streaming: true }],
} };
type Saved = SeededTranscript;
function memoryFiles(saved: readonly Saved[] = [], index?: string) {
  const disk = memoryTranscripts(saved);
  if (index !== undefined) disk.files.set(transcriptIndexName(1), index);
  return { ...disk, savedIds: disk.oldestFirst, name: disk.nameOf };
}
// The daemon's profile names the saved session as the home; its transcript never arrives while connecting.
const profile: MinibotProfile = { name: 'Mini', shape: 'squircle', color: '#3EF0B1', tone: 'warm', onboarded: true, updatedAt: 1, home: { sessionId: ref.sessionId, projectId: 'project', cwd: '/synthetic' } };
function runtime(transcriptFiles: TranscriptFiles, machines: MachineList = { machines: [{ environmentId: 'a', name: 'Synthetic', baseUrl: 'https://a.test', state: 'paired', history: [] }], unsaved: false }) {
  const scheduler = createManualScheduler();
  const status = { kind: 'connecting' } as const, changed = new Set<() => void>();
  const grace = createConnectionGrace(status, { network: true, onChange: () => { for (const fn of changed) fn(); } });
  grace.start(); graces.push(grace);
  const value = createLiveRuntime({ host: createMockHost({ scenario: 'empty', scheduler }), preference: { read: async () => ref.environmentId, write: async () => {} }, transcriptFiles,
    machines: { status: () => status, subscribeStatus: () => () => {}, subscribe: (topic, _params, handlers) => {
      if (topic === 'minibot.profile') queueMicrotask(() => (handlers.snapshot as (value: MinibotProfile, cursor: string) => void)(profile, '1'));
      return { close() {}, restart() {}, input() {} };
    } },
    connection: () => grace.connection,
    machineList: { getSnapshot: () => machines, subscribe: fn => { changed.add(fn); return () => { changed.delete(fn); }; } }, pair: async () => {}, retryPairing: async () => {}, reconnect() {}, disconnect: async () => {}, dispose() {},
  });
  return { value };
}
afterEach(() => { for (const grace of graces.splice(0)) grace.stop(); jest.useRealTimers(); });

test('a saved running transcript paints idle/read-only without changing the raw resumable copy', async () => {
  const disk = memoryFiles([{ ref, value: copy, cursor: 'saved-cursor', savedAt: 100 }]);
  jest.useFakeTimers();
  const { value } = runtime(disk.api), view = await render(<LiveApp runtime={value} />);
  await act(async () => { await jest.advanceTimersByTimeAsync(10); });
  expect(view.getByText('Saved answer')).toBeOnTheScreen();
  expect(view.queryByLabelText('Connecting to Synthetic')).not.toBeOnTheScreen();
  await act(async () => jest.advanceTimersByTime(CONNECTING_SHOWN_AFTER_MS));
  expect(view.getByLabelText('Connecting to Synthetic')).toBeOnTheScreen();
  expect(view.queryByText('Working…')).not.toBeOnTheScreen();
  expect(view.getByRole('button', { name: 'Send' })).toBeDisabled();
  expect(view.queryByRole('button', { name: 'Stop' })).not.toBeOnTheScreen();
  const lease = value.source.client.sessions.acquire(ref, { view: 'chat', retention: 'opened' });
  expect(lease.getSnapshot()).toMatchObject({ kind: 'stale', value: { session: { busy: true } } });
  lease.release(); await view.unmount();
  value.dispose();
  expect(disk.copyOf(refKey(ref))).toMatchObject({ cursor: 'saved-cursor', value: { session: { busy: true } } });
});

test('a corrupt cache key is a miss, never a different saved conversation', async () => {
  const disk = memoryFiles([], JSON.stringify({ v: 1, entries: [{ key: 'not a reference', projectId: 'project', revision: 3, bytes: 1, savedAt: 1 }] }));
  disk.files.set(`${encodeURIComponent('not a reference')}.3.json`, JSON.stringify({ value: copy }));
  const { value } = runtime(disk.api), view = await render(<LiveApp runtime={value} />);
  await act(async () => {});
  expect(view.getByRole('progressbar', { name: 'Loading Mini' })).toBeOnTheScreen();
  expect(view.queryByText('Saved answer')).not.toBeOnTheScreen();
  await view.unmount(); value.dispose();
});

/** A runtime over an empty saved cache whose session topic the test feeds by hand, and the file writes it made. */
function feedRuntime(seeded: readonly Saved[] = [], paired: readonly SavedMachine[] = []) {
  const disk = memoryFiles(seeded);
  const feeds = new Map<string, (session: HostSession) => void>();
  const value = createLiveRuntime({ host: createMockHost({ scenario: 'empty', scheduler: createManualScheduler() }), preference: { read: async () => null, write: async () => {} }, transcriptFiles: disk.api,
    machines: { status: () => ({ kind: 'connecting' }), subscribeStatus: () => () => {}, subscribe: (topic, params, handlers) => {
      if (topic === 'session') feeds.set((params as { sessionId: string }).sessionId, session => (handlers.snapshot as (value: unknown, cursor: string) => void)({ kind: 'snapshot', value: session }, String(session.revision)));
      return { close() {}, restart() {}, input() {} };
    } },
    machineList: { getSnapshot: () => ({ machines: paired, unsaved: false }), subscribe: () => () => {} }, pair: async () => {}, retryPairing: async () => {}, reconnect() {}, disconnect: async () => {}, dispose() {},
  });
  const transcript = (sessionId: string, text: string, revision = 1): HostSession => ({ ...copy, revision, status: 'idle', session: { ...copy.session, id: sessionId, busy: false, blocks: [{ id: 'answer', role: 'assistant', text }] } });
  /** Opens the conversation, serves it once, and keeps the lease open until `close`. */
  function open(sessionId: string, text: string, revision = 1) {
    const lease = value.source.client.sessions.acquire({ environmentId: 'a', sessionId }, { view: 'chat', retention: 'opened' });
    feeds.get(sessionId)!(transcript(sessionId, text, revision));
    return { serve: (next: string, at: number) => feeds.get(sessionId)!(transcript(sessionId, next, at)), close: () => lease.release() };
  }
  const saved = () => disk.entries().map(entry => [JSON.parse(entry.key)[1], (disk.copyOf(entry.key).value.session.blocks![0] as { text: string }).text]).reverse();
  return { value, disk, open, saved, serve: (sessionId: string, text: string, revision: number) => feeds.get(sessionId)!(transcript(sessionId, text, revision)), settle: () => new Promise(resolve => setTimeout(resolve, 0)) };
}

test('the saved transcripts keep the seven most recently closed conversations', async () => {
  const f = feedRuntime();
  for (let index = 1; index <= 8; index++) f.open(`s${index}`, `text ${index}`).close();
  await f.settle();
  expect(f.saved().map(([id]) => id)).toEqual(['s2', 's3', 's4', 's5', 's6', 's7', 's8']);
  f.value.dispose();
});

test('the saved transcripts drop the oldest once their serialized copies pass 64 MiB', async () => {
  const f = feedRuntime();
  f.open('kept-1', 'a'.repeat(33_000_000)).close(); f.open('kept-2', 'b'.repeat(33_000_000)).close();
  await f.settle();
  expect(f.saved().map(([id]) => id)).toEqual(['kept-1', 'kept-2']);
  f.open('large', 'c'.repeat(35_000_000)).close();
  await f.settle();
  expect(f.saved().map(([id]) => id)).toEqual(['large']);
  // 22.4 million three-byte characters: 67.2 MB once encoded, past the budget on their own.
  f.open('wide', '€'.repeat(22_400_000)).close();
  await f.settle();
  expect(f.saved().map(([id]) => id)).toEqual(['large']);
  f.value.dispose();
}, 60_000);

// Review B-F1: the daemon's resume cursor ignores the view, so a full read resumed from a chat copy answers "unchanged"
// and its recorded output never arrives. Defects: a full read starts from the saved chat copy, or a full copy replaces it.
test('the saved transcripts serve and keep chat views only', async () => {
  const f = feedRuntime();
  f.open('shared', 'chat copy').close();
  await f.settle();
  const full = f.value.source.client.sessions.acquire({ environmentId: 'a', sessionId: 'shared' }, { view: 'full', retention: 'transient' });
  expect(full.getSnapshot().kind).toBe('loading');
  f.serve('shared', 'full output', 2);
  full.release();
  f.open('shared', 'chat copy').close();
  await f.settle();
  expect(f.saved()).toEqual([['shared', 'chat copy']]);
  f.value.dispose();
});

test('a reopened conversation saves its newest copy without rewriting the file on every update', async () => {
  const f = feedRuntime();
  f.open('reopened', 'first').close();
  await f.settle();
  const writes = f.disk.writes.length;
  const chat = f.open('reopened', 'first', 2);
  for (let revision = 3; revision < 23; revision++) { chat.serve(`streamed ${revision}`, revision); await f.settle(); }
  expect(f.disk.writes.length).toBe(writes);
  f.value.dispose();
  expect(f.saved()).toEqual([['reopened', 'streamed 22']]);
});

// Owner report (MiniBot Mac, same client): reopening a conversation flashed an orange offline line. Defects: a copy kept
// from an earlier open shows an offline banner or a "Refreshing" label while its machine is connected and the feed is
// still answering, or a machine that then disconnects no longer says so.
// Defects: a reconnect that lands within the wait still flashes the island, or a second drop restarts from the first drop's clock.
test('a kept copy refreshes silently on a connected machine, and says the machine is offline once a disconnect lasts', async () => {
  const statusListeners = new Set<() => void>(), machines: MachineList = { machines: [{ environmentId: 'a', name: 'Synthetic', baseUrl: 'https://a.test', state: 'paired', history: [] }], unsaved: false };
  let status = { kind: 'open' } as never;
  jest.useFakeTimers();
  const changed = new Set<() => void>(), grace = createConnectionGrace(status, { network: true, onChange: () => { for (const fn of changed) fn(); } });
  graces.push(grace);
  const value = createLiveRuntime({ host: createMockHost({ scenario: 'empty', scheduler: createManualScheduler() }), preference: { read: async () => ref.environmentId, write: async () => {} },
    cache: { read: target => target.sessionId === ref.sessionId ? { value: copy, cursor: 'kept' } : undefined, keep() {}, forget() {}, forgetMachine() {} },
    machines: { status: () => status, subscribeStatus: (_env, fn) => { const listener = () => fn(status); statusListeners.add(listener); return () => { statusListeners.delete(listener); }; }, subscribe: (topic, _params, handlers) => {
      if (topic === 'minibot.profile') queueMicrotask(() => (handlers.snapshot as (value: MinibotProfile, cursor: string) => void)(profile, '1'));
      return { close() {}, restart() {}, input() {} };
    } },
    connection: () => grace.connection,
    machineList: { getSnapshot: () => machines, subscribe: fn => { changed.add(fn); return () => { changed.delete(fn); }; } }, pair: async () => {}, retryPairing: async () => {}, reconnect() {}, disconnect: async () => {}, dispose() {},
  });
  const view = await render(<LiveApp runtime={value} />);
  await act(async () => { await jest.advanceTimersByTimeAsync(10); });
  expect(view.getByText('Saved answer')).toBeOnTheScreen();
  expect(view.queryByText('Synthetic is offline')).not.toBeOnTheScreen();
  expect(view.queryByText(/Refreshing/)).not.toBeOnTheScreen();
  const set = async (next: object) => { await act(async () => { status = next as never; grace.update(status); for (const listener of statusListeners) listener(); }); };
  await set({ kind: 'reconnecting', attempt: 1, lastError: { reason: 'socket', message: 'Connection lost' }, nextRetryAt: null });
  await act(async () => jest.advanceTimersByTime(3_000));
  await set({ kind: 'open' });
  await act(async () => jest.advanceTimersByTime(10_000));
  expect(view.queryByText('Synthetic is offline')).not.toBeOnTheScreen();
  await set({ kind: 'reconnecting', attempt: 1, lastError: { reason: 'socket', message: 'Connection lost' }, nextRetryAt: null });
  await act(async () => jest.advanceTimersByTime(RECONNECT_GRACE_MS - 1));
  expect(view.queryByText('Synthetic is offline')).not.toBeOnTheScreen();
  await act(async () => jest.advanceTimersByTime(1));
  expect(view.getByText('Synthetic is offline')).toBeOnTheScreen();
  await view.unmount();
});

function machineDataRuntime(initial: readonly SavedMachine[], error?: string) {
  const calls: unknown[][] = [], listeners = new Set<() => void>();
  const disk = memoryFiles([{ ref: { environmentId: 'b', sessionId: 'on-b' }, value: { ...copy, session: { ...copy.session, id: 'on-b' } }, savedAt: 1 },
    { ref: { environmentId: 'a', sessionId: 'on-a' }, value: { ...copy, session: { ...copy.session, id: 'on-a' } }, savedAt: 1 }]);
  let machines: MachineList = { machines: initial, unsaved: false, ...(error ? { error } : {}) };
  const caches: DiskCaches = { lists: { read: () => undefined, write() {}, forget() {} }, values: { read: () => undefined, write() {}, forget() {}, retainProjects() {} }, drafts: { read: () => ({}), write() {}, forget() {} }, queuedSends: { read: () => [], put() {}, remove() {}, forget() {} }, flush() {}, forget: id => { calls.push(['forget', id]); },
    sweepMachineData: paired => { calls.push(['sweep', [...paired]]); }, dropMemory() {}, dispose() {} };
  const value = createLiveRuntime({ host: createMockHost({ scenario: 'empty', scheduler: createManualScheduler() }), preference: { read: async () => null, write: async () => {} }, caches, transcriptFiles: disk.api,
    machines: { status: () => ({ kind: 'connecting' }), subscribeStatus: () => () => {}, subscribe: () => ({ close() {}, restart() {}, input() {} }) },
    machineList: { getSnapshot: () => machines, subscribe: fn => { listeners.add(fn); return () => { listeners.delete(fn); }; } }, pair: async () => {}, retryPairing: async () => {}, reconnect() {}, disconnect: async () => {}, dispose() {},
  });
  const savedIds = disk.savedIds;
  return { value, calls, savedIds, settle: () => new Promise(resolve => setTimeout(resolve, 0)), set(next: readonly SavedMachine[]) { machines = { machines: next, unsaved: false }; for (const fn of listeners) fn(); } };
}
const machine = (environmentId: string, state: SavedMachine['state']): SavedMachine => ({ environmentId, name: environmentId, baseUrl: `https://${environmentId}.test`, state, history: [] });

test('a launch deletes the saved lists and transcripts of every machine that is not paired, and keeps the paired ones', async () => {
  const f = machineDataRuntime([machine('a', 'paired'), machine('b', 'disconnected')]);
  await f.settle();
  expect(f.calls).toContainEqual(['sweep', ['a']]);
  expect(f.savedIds()).toEqual(['on-a']);
  f.value.dispose();
});

test('a launch whose machine list failed to load deletes nothing', async () => {
  const f = machineDataRuntime([], 'Saved machines unavailable');
  await f.settle();
  expect(f.calls).toEqual([]);
  expect(f.savedIds()).toEqual(['on-a', 'on-b']);
  f.value.dispose();
});

test("disconnecting a machine deletes its saved lists and transcripts once, and nothing of another machine", async () => {
  const f = machineDataRuntime([machine('a', 'paired'), machine('b', 'paired')]);
  await f.settle();
  f.set([machine('a', 'disconnected'), machine('b', 'paired')]);
  f.set([machine('a', 'disconnected'), machine('b', 'paired')]);
  await f.settle();
  expect(f.calls.filter(([kind]) => kind === 'forget')).toEqual([['forget', 'a']]);
  expect(f.savedIds()).toEqual(['on-b']);
  f.value.dispose();
});

function draftCaches() {
  let saved: Record<string, SavedDraft> = {};
  const caches: DiskCaches = { lists: { read: () => undefined, write() {}, forget() {} }, values: { read: () => undefined, write() {}, forget() {}, retainProjects() {} },
    drafts: { read: () => saved, write(key, draft) { const { [key]: _gone, ...rest } = saved; saved = draft ? { ...rest, [key]: draft } : rest; }, forget(id) { saved = Object.fromEntries(Object.entries(saved).filter(([key]) => JSON.parse(key)[0] !== id)); } },
    queuedSends: { read: () => [], put() {}, remove() {}, forget() {} },
    flush() {}, forget(id) { caches.drafts.forget(id); }, sweepMachineData() {}, dropMemory() {}, dispose() {} };
  return { caches, saved: () => saved };
}
function draftRuntime(caches: DiskCaches, machines: readonly SavedMachine[] = [machine('a', 'paired'), machine('b', 'paired')]) {
  let list: MachineList = { machines, unsaved: false };
  const listeners = new Set<() => void>();
  const value = createLiveRuntime({ host: createMockHost({ scenario: 'empty', scheduler: createManualScheduler() }), preference: { read: async () => null, write: async () => {} }, caches, transcriptFiles: memoryFiles().api,
    machines: { status: () => ({ kind: 'connecting' }), subscribeStatus: () => () => {}, subscribe: () => ({ close() {}, restart() {}, input() {} }) },
    machineList: { getSnapshot: () => list, subscribe: fn => { listeners.add(fn); return () => { listeners.delete(fn); }; } }, pair: async () => {}, retryPairing: async () => {}, reconnect() {}, disconnect: async () => {}, dispose() {},
  });
  return { value, set(next: readonly SavedMachine[]) { list = { machines: next, unsaved: false }; for (const fn of listeners) fn(); } };
}

test("a conversation's text and each machine's side chat text are back after a relaunch; files are not", () => {
  const disk = draftCaches(), first = draftRuntime(disk.caches);
  first.value.drafts.change(ref, 'Unsent to Mini');
  first.value.drafts.add(ref, [{ uri: 'file:///picked.png', name: 'picked.png', mimeType: 'image/png', size: 1 }]);
  first.value.drafts.side.change('a', 'A side chat on a');
  first.value.dispose();
  expect(disk.saved()).toEqual({ [refKey(ref)]: { text: 'Unsent to Mini' }, [JSON.stringify(['a'])]: { text: 'A side chat on a' } });
  const second = draftRuntime(disk.caches);
  expect(second.value.drafts.read(ref)).toMatchObject({ text: 'Unsent to Mini', files: [] });
  expect(second.value.drafts.side.read('a')).toBe('A side chat on a');
  expect(second.value.drafts.side.read('b')).toBe('');
  second.value.dispose();
});

test('an accepted message clears its saved draft, and a disconnected machine loses its drafts', () => {
  const disk = draftCaches(), runtime = draftRuntime(disk.caches);
  runtime.value.drafts.change(ref, 'Sent soon');
  runtime.value.drafts.change({ environmentId: 'b', sessionId: 'kept' }, 'On b');
  const { revision } = runtime.value.drafts.read(ref);
  runtime.value.drafts.submitted(ref, revision);
  runtime.value.drafts.accepted(ref, revision);
  expect(Object.keys(disk.saved())).toEqual([refKey({ environmentId: 'b', sessionId: 'kept' })]);
  runtime.value.drafts.change(ref, 'Typed again');
  runtime.set([machine('a', 'disconnected'), machine('b', 'paired')]);
  expect(Object.keys(disk.saved())).toEqual([refKey({ environmentId: 'b', sessionId: 'kept' })]);
  expect(runtime.value.drafts.read(ref).text).toBe('');
  runtime.value.dispose();
});

test('a composer open on a machine that is disconnected hears its draft go, and the same text typed after a reconnect is saved', () => {
  const disk = draftCaches(), runtime = draftRuntime(disk.caches);
  runtime.value.drafts.change(ref, 'Typed before the disconnect');
  const heard = jest.fn();
  runtime.value.drafts.subscribe(heard);
  runtime.set([machine('a', 'disconnected'), machine('b', 'paired')]);
  expect(heard).toHaveBeenCalled();
  expect(runtime.value.drafts.read(ref).text).toBe('');
  runtime.set([machine('a', 'paired'), machine('b', 'paired')]);
  runtime.value.drafts.change(ref, 'Typed before the disconnect');
  expect(disk.saved()).toEqual({ [refKey(ref)]: { text: 'Typed before the disconnect' } });
  runtime.value.dispose();
});

test('a launch reads only the saved index, and opening a conversation reads only its own file', async () => {
  const saved = ['one', 'two', 'three'].map((sessionId, index): Saved => ({ ref: { environmentId: 'a', sessionId }, value: { ...copy, session: { ...copy.session, id: sessionId } }, savedAt: index }));
  const f = feedRuntime(saved, [machine('a', 'paired')]);
  expect(f.disk.reads).toEqual([transcriptIndexName(1)]);
  const lease = f.value.source.client.sessions.acquire({ environmentId: 'a', sessionId: 'two' }, { view: 'chat', retention: 'opened' });
  expect(lease.getSnapshot()).toMatchObject({ kind: 'stale', cause: 'saved', value: { session: { id: 'two' } } });
  expect(f.disk.reads).toEqual([transcriptIndexName(1), f.disk.name({ environmentId: 'a', sessionId: 'two' })]);
  lease.release(); f.value.dispose();
});

test("a saved copy whose file doesn't match its index entry is a miss and is forgotten", async () => {
  const f = feedRuntime([{ ref: { environmentId: 'a', sessionId: 'moved' }, value: { ...copy, session: { ...copy.session, id: 'moved' } }, savedAt: 1 }], [machine('a', 'paired')]);
  expect(f.disk.savedIds()).toEqual(['moved']);
  f.disk.files.set(f.disk.name({ environmentId: 'a', sessionId: 'moved' }), JSON.stringify({ value: { ...copy, revision: 9, session: { ...copy.session, id: 'moved' } } }));
  const lease = f.value.source.client.sessions.acquire({ environmentId: 'a', sessionId: 'moved' }, { view: 'chat', retention: 'opened' });
  expect(lease.getSnapshot().kind).toBe('loading');
  lease.release(); await f.settle();
  expect(f.disk.savedIds()).toEqual([]);
  f.value.dispose();
});

test('a conversation still open when the app leaves the foreground is saved', async () => {
  const listen = jest.mocked(AppState.addEventListener), before = listen.mock.calls.length;
  const f = feedRuntime();
  const changes = listen.mock.calls.slice(before).map(([, handler]) => handler as (state: string) => void);
  f.open('open-now', 'still reading');
  const transient = f.value.source.client.sessions.acquire({ environmentId: 'a', sessionId: 'followed' }, { view: 'chat', retention: 'transient' });
  f.serve('followed', 'a status follow', 1);
  await f.settle();
  expect(f.disk.savedIds()).toEqual([]);
  for (const change of changes) change('background');
  expect(f.saved()).toEqual([['open-now', 'still reading']]);
  transient.release(); f.value.dispose();
});

test("a launch opens the chosen machine's home chat from its saved profile before any screen renders", async () => {
  const topics: { topic: string; params: unknown }[] = [];
  const caches: DiskCaches = { lists: { read: () => undefined, write() {}, forget() {} },
    values: { read: ((env: string, key: string) => env === 'a' && key === valueKey('minibot.profile', {}) ? { value: profile, savedAt: 1 } : undefined) as DiskCaches['values']['read'], write() {}, forget() {}, retainProjects() {} },
    drafts: { read: () => ({}), write() {}, forget() {} }, queuedSends: { read: () => [], put() {}, remove() {}, forget() {} }, flush() {}, forget() {}, sweepMachineData() {}, dropMemory() {}, dispose() {} };
  const value = createLiveRuntime({ host: createMockHost({ scenario: 'empty', scheduler: createManualScheduler() }), preference: { read: async () => 'a', write: async () => {} }, caches, transcriptFiles: memoryFiles().api,
    machines: { status: () => ({ kind: 'connecting' }), subscribeStatus: () => () => {}, subscribe: (topic, params) => { topics.push({ topic, params }); return { close() {}, restart() {}, input() {} }; } },
    machineList: { getSnapshot: () => ({ machines: [machine('a', 'paired')], unsaved: false }), subscribe: () => () => {} }, pair: async () => {}, retryPairing: async () => {}, reconnect() {}, disconnect: async () => {}, dispose() {},
  });
  await act(async () => {});
  expect(topics.filter(item => item.topic === 'session')).toEqual([{ topic: 'session', params: { sessionId: ref.sessionId, view: 'chat' } }]);
  value.dispose();
});
