import type { HostDataSource, HostStatus, SubscribeOptions, SubscriptionHandlers, TopicParams } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { HostProject, HostSession, HostSessionSummary, SessionSearchResult, TopicName } from '@minicode/protocol';
import { DEMO } from '../testing/chat';
import { ClientCommands, draftKey } from './commands';
import { serveMachines } from '../testing/machines';
import { acquireSession, disposeSessionStore } from './sessionStore';
import { projectGroupKey, WORK_SETTLE_MS } from '@minicode/core';
import { disposeSessionIndexes, feedKey, getSessionIndex, holdSessionIndex, homeRowStatus, placeStatus, SEARCH_DEBOUNCE_MS, type HomeItem, type SessionIndex } from './sessionIndex';
import { machineCaches } from './clientRuntime';
import { fakeFileSystem } from '../testing/fakeFileSystem';
import * as transcriptCache from './transcriptCache';
import { readTranscript, saveTranscript } from './transcriptCache';

const demo = DEMO;
const remote = 'mock-remote';
type Mock = ReturnType<typeof createMockHost>;
/** The real mock host, counting open subscriptions per topic and recording calls. */
function decorated(source: Mock, call?: HostDataSource['call']) {
  const open = new Map<TopicName, number>();
  const subscribes: { topic: TopicName; options?: SubscribeOptions }[] = [];
  const calls: { method: string; params: unknown }[] = [];
  const host: HostDataSource = Object.assign(Object.create(source) as HostDataSource, {
    call: ((method, params, options) => { calls.push({ method, params }); return (call ?? source.call)(method, params, options); }) as HostDataSource['call'],
    subscribe: ((topic, params, handlers, options) => {
      subscribes.push({ topic, options });
      open.set(topic, (open.get(topic) ?? 0) + 1);
      const subscription = source.subscribe(topic, params, handlers, options);
      let closed = false;
      return { ...subscription, close() { if (!closed) { closed = true; open.set(topic, open.get(topic)! - 1); } subscription.close(); } };
    }) as HostDataSource['subscribe'],
  });
  return { host, open: (topic: TopicName) => open.get(topic) ?? 0, subscribes, calls };
}
async function flush(scheduler: ReturnType<typeof createManualScheduler>, ms = 0) {
  for (let round = 0; round < 8; round++) { scheduler.advance(ms); await Promise.resolve(); await Promise.resolve(); }
}
function frame() { jest.advanceTimersByTime(16); }
const rows = (items: readonly HomeItem[]) => items.flatMap(item => item.kind === 'row' ? [item] : []);
const ids = (items: readonly HomeItem[]) => rows(items).map(item => item.session.id);

/** The demo machine served twice. */
async function connected(scenario: 'demo' | 'stress' | 'agents' = 'demo', call?: HostDataSource['call']) {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario, scheduler });
  const counted = decorated(source, call);
  serveMachines({ [demo]: counted.host, [remote]: counted.host });
  await flush(scheduler);
  return { scheduler, source, ...counted };
}

beforeEach(() => { jest.useFakeTimers(); });
afterEach(() => { disposeSessionIndexes(); disposeSessionStore(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

function resumableLists({ answered = true } = {}) {
  const scheduler = createManualScheduler(), source = createMockHost({ scenario: 'empty', scheduler });
  scheduler.advance(0);
  const open = source.status;
  let status = open;
  const listeners = new Set<(status: HostStatus) => void>();
  let projects!: SubscriptionHandlers<'projects'>;
  const lists = new Map<string, { handlers: SubscriptionHandlers<'sessions.list'>; params: TopicParams<'sessions.list'>; options?: SubscribeOptions; restart: jest.Mock }>();
  const served: HostDataSource = Object.assign(Object.create(source) as HostDataSource, {
    onStatus: (listener: (status: HostStatus) => void) => { listeners.add(listener); return () => listeners.delete(listener); },
    subscribe: ((topic, params, handlers, options) => {
      if (topic === 'projects') projects = handlers as SubscriptionHandlers<'projects'>;
      else if (topic === 'sessions.list') {
        const listParams = params as TopicParams<'sessions.list'>;
        const restart = jest.fn();
        lists.set(listParams.projectId, { handlers: handlers as SubscriptionHandlers<'sessions.list'>, params: listParams, options, restart });
        return { close() {}, restart, input() {} };
      } else return source.subscribe(topic, params, handlers, options);
      return { close() {}, restart() {}, input() {} };
    }) as HostDataSource['subscribe'],
  });
  Object.defineProperty(served, 'status', { get: () => status });
  serveMachines({ [demo]: served });
  const index = getSessionIndex(demo);
  const projectRows: HostProject[] = ['a', 'b'].map(id => ({ id, name: id, cwd: `/${id}` }));
  const summary = (id: string): HostSessionSummary => ({ id, projectId: id, title: id, cwd: `/${id}`, harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised', status: 'idle', revision: 1, createdAt: 1, updatedAt: 1, latestTurn: { runId: id, state: 'settled' } });
  if (answered) {
    projects.snapshot(projectRows, 'projects');
    for (const project of projectRows) lists.get(project.id)!.handlers.snapshot([summary(project.id)], `cursor-${project.id}`);
  }
  frame();
  const changeStatus = (next: HostStatus) => { status = next; for (const listener of listeners) listener(next); };
  return {
    source, index, lists, projectRows, projects, summary,
    drop: () => changeStatus({ kind: 'reconnecting', attempt: 1, lastError: { reason: 'disconnected', message: 'Offline' }, nextRetryAt: null }),
    open: () => changeStatus(open),
    writes: () => { machineCaches.flush(); return fakeFileSystem.operations().filter(operation => operation.op === 'move' && /\/lists\/[0-9a-f]{8}\.json$/.test(operation.to ?? '')).length; },
  };
}

test('reading Home with many parents looks at each session a fixed number of times', () => {
  const w = resumableLists();
  let reads = 0;
  const parents = 60, sessions = 600;
  const list = Array.from({ length: sessions }, (_, index): HostSessionSummary => {
    const parentSessionId = index < parents ? undefined : `a${index % parents}`;
    return Object.defineProperty({ ...w.summary('a'), id: `a${index}` }, 'parentSessionId', { enumerable: true, get() { reads++; return parentSessionId; } });
  });
  w.lists.get('a')!.handlers.snapshot(list, 'many');
  frame();
  reads = 0;
  expect(w.index.getRowItems(false)).toHaveLength(parents + 1);
  expect(reads).toBeLessThanOrEqual(sessions * 6);
});

// Owner ruling 2026-11-03. Defects: an agent a session started in another project gets a row in
// that project's list, or its parent's count leaves out the agents that run elsewhere.
test('Home nests every attached agent under its parent, whatever project it runs in', () => {
  const w = resumableLists();
  w.projects.event([...w.projectRows, { id: 'hidden', name: 'hidden', cwd: '/hidden', unlisted: true }], 'p2');
  const child = (id: string, projectId: string, parentSessionId: string): HostSessionSummary => ({
    ...w.summary(projectId), id, parentSessionId, status: 'running', latestTurn: { runId: id, state: 'running' },
  });
  w.lists.get('a')!.handlers.snapshot([w.summary('a'), child('same', 'a', 'a')], 'a2');
  w.lists.get('b')!.handlers.snapshot([{ ...w.summary('b'), seenAt: 1, revision: 2 }, child('cross', 'b', 'a'), child('deep', 'b', 'cross')], 'b2');
  w.lists.get('hidden')!.handlers.snapshot([child('hidden', 'hidden', 'a')], 'h1');
  frame();
  const all = w.index.selectHomeItems('projects', new Set(), '');
  expect(ids(all)).toEqual(['a', 'b']);
  expect(rows(all).find(row => row.session.id === 'a')?.agentsRunning).toBe(3);
  expect(ids(w.index.selectHomeItems('projects', new Set(), '', 'a'))).toEqual(['a']);
  expect(ids(w.index.selectHomeItems('projects', new Set(), '', 'b'))).toEqual(['b']);
});

test('Home counts running, sending and background direct children once while excluding waiting agents', () => {
  const w = resumableLists();
  const child = (id: string, extra: Partial<HostSessionSummary>): HostSessionSummary => ({
    ...w.summary('a'), id, parentSessionId: 'a', ...extra,
  });
  w.lists.get('a')!.handlers.snapshot([
    w.summary('a'),
    child('running', { status: 'running', latestTurn: { runId: 'r', state: 'running' } }),
    ...Array.from({ length: 7 }, (_, index) => child(`bg-${index}`, { backgroundTasks: 1 })),
    child('sending', { sending: true }),
    child('waiting', { status: 'running', needsInput: true }),
  ], 'a-active');
  frame();
  const all = w.index.selectHomeItems('projects', new Set(), '');
  expect(rows(all).find(row => row.session.id === 'a')?.agentsRunning).toBe(9);
});

// Owner ruling 2026-10-23. Defect: a project header's Working count leaves out the rows whose
// turn ended into background commands, which its Working group lists.
test("a project header counts background rows as working", () => {
  const w = resumableLists();
  w.lists.get('a')!.handlers.snapshot([{ ...w.summary('a'), id: 'a-bg', backgroundTasks: 1 }, w.summary('a')], 'a2');
  frame();
  const header = w.index.selectHomeItems('projects', new Set(), '').find(item => item.kind === 'header' && item.projectId === 'a');
  expect(header?.kind === 'header' && header.counts).toEqual({ total: 2, needs: 0, working: 1, done: 1 });
});

// J2 and J4 (journeys.perf.test.tsx). Defects: a streaming session's flush repaints Home, or a
// change a row shows (a rename, a new status) is swallowed with the flushes, or getSummary lags.
test('a running session keeps its row while upserts change only its revision, time or context', () => {
  const w = resumableLists();
  const list = w.lists.get('a')!.handlers;
  const running: HostSessionSummary = { ...w.summary('a'), status: 'running', revision: 2, updatedAt: 2, latestTurn: { runId: 'r', state: 'running', dispatchedAt: 2 } };
  list.event({ kind: 'upsert', session: running }, 'c1'); frame();
  const rows = w.index.getRowItems(false);
  const row = rows.find(item => item.session.id === 'a')!;
  expect(row.session.status).toBe('running');
  for (let step = 3; step < 6; step++) {
    list.event({ kind: 'upsert', session: { ...running, revision: step, updatedAt: step, context: { used: step, window: 100 } } }, `c${step}`); frame();
    expect(w.index.getRowItems(false)).toBe(rows);
    expect(w.index.getSummary('a')?.revision).toBe(step);
  }
  list.event({ kind: 'upsert', session: { ...running, revision: 6, updatedAt: 6, title: 'Renamed' } }, 'c6'); frame();
  expect(w.index.getRowItems(false).find(item => item.session.id === 'a')?.session.title).toBe('Renamed');
  list.event({ kind: 'upsert', session: { ...running, revision: 7, updatedAt: 7, title: 'Renamed', status: 'idle', latestTurn: { runId: 'r', state: 'settled' } } }, 'c7'); frame();
  expect(w.index.getRowItems(false).find(item => item.session.id === 'a')?.session).toMatchObject({ status: 'idle', updatedAt: 7 });
});

test('the attached session list stays stable for root updates and carries current attached rows across projects', () => {
  const w = resumableLists();
  const foreign = w.lists.get('b')!.handlers;
  const agent = { ...w.summary('b'), parentSessionId: 'a', status: 'running' as const, revision: 2 };
  foreign.event({ kind: 'upsert', session: agent }, 'attached'); frame();
  const attached = w.index.getAttachedSessions();
  expect(attached).toEqual([agent]);
  w.lists.get('a')!.handlers.event({ kind: 'upsert', session: { ...w.summary('a'), revision: 2, title: 'Updated root' } }, 'root'); frame();
  expect(w.index.getAttachedSessions()).toBe(attached);
  expect(w.index.getSummary('a')?.title).toBe('Updated root');

  const streamed = { ...agent, revision: 3, context: { used: 40, window: 100 } };
  foreign.event({ kind: 'upsert', session: streamed }, 'context'); frame();
  expect(w.index.getAttachedSessions()).toEqual([streamed]);
  foreign.event({ kind: 'upsert', session: { ...streamed, revision: 4, parentSessionId: null } }, 'detached'); frame();
  expect(w.index.getAttachedSessions()).toEqual([]);
  foreign.event({ kind: 'upsert', session: { ...agent, revision: 5 } }, 'reattached'); frame();
  foreign.event({ kind: 'remove', sessionId: 'b' }, 'removed'); frame();
  expect(w.index.getAttachedSessions()).toEqual([]);
});

function homeRow(w: { index: SessionIndex }, id: string) { return w.index.getRowItems(false).find(item => item.session.id === id)!; }
function shown(w: { index: SessionIndex }, id = 'a') { const row = homeRow(w, id); return [homeRowStatus(row), placeStatus(row)]; }
function workedThenEnded(state: 'settled' | 'failed' | 'stopped', patch: Partial<HostSessionSummary> = {}) {
  const w = resumableLists(), list = w.lists.get('a')!.handlers;
  const running: HostSessionSummary = { ...w.summary('a'), status: 'running', revision: 2, updatedAt: 2, latestTurn: { runId: 'r1', state: 'running', startedAt: 2 } };
  list.event({ kind: 'upsert', session: running }, 'c1'); frame();
  expect(homeRowStatus(homeRow(w, 'a'))).toBe('working');
  list.event({ kind: 'upsert', session: { ...running, revision: 3, updatedAt: 3, status: 'idle', latestTurn: { runId: 'r1', state, startedAt: 2, endedAt: 3 }, ...patch } }, 'c2'); frame();
  return { ...w, list, running };
}

test('a session between two turns shows its outcome in its Working place and repaints nothing while other projects change', () => {
  const w = workedThenEnded('settled');
  const held = homeRow(w, 'a');
  expect(shown(w)).toEqual(['unseen', 'working']);
  w.lists.get('b')!.handlers.event({ kind: 'upsert', session: { ...w.summary('b'), revision: 2, title: 'Renamed' } }, 'b2'); frame();
  expect(homeRow(w, 'a')).toBe(held);
  jest.advanceTimersByTime(2_607 - 32);
  expect(shown(w)).toEqual(['unseen', 'working']);
  w.list.event({ kind: 'upsert', session: { ...w.running, revision: 4, updatedAt: 4, latestTurn: { runId: 'r2', state: 'running', startedAt: 4 } } }, 'c3'); frame();
  jest.advanceTimersByTime(10_000);
  expect(shown(w)).toEqual(['working', 'working']);
});

test.each([['settled', 'unseen'], ['failed', 'failed']] as const)('a %s session shows Home its outcome at once and leaves its place once the buffer ends, with no further event', (state, status) => {
  const w = workedThenEnded(state);
  expect(shown(w)).toEqual([status, 'working']);
  const told = jest.fn();
  w.index.subscribe(told);
  jest.advanceTimersByTime(WORK_SETTLE_MS + 16);
  expect(told).toHaveBeenCalled();
  expect(shown(w)).toEqual([status, status]);
});

test('a session that ended while a chat covered Home has left its place on the first look back', () => {
  const w = resumableLists(), list = w.lists.get('a')!.handlers;
  const running: HostSessionSummary = { ...w.summary('a'), status: 'running', revision: 2, latestTurn: { runId: 'r', state: 'running' } };
  list.event({ kind: 'upsert', session: running }, 'c1'); frame();
  expect(homeRowStatus(homeRow(w, 'a'))).toBe('working');
  list.event({ kind: 'upsert', session: { ...running, revision: 3, status: 'idle', latestTurn: { runId: 'r', state: 'settled' } } }, 'c2'); frame();
  jest.advanceTimersByTime(WORK_SETTLE_MS + 16);
  expect(shown(w)).toEqual(['unseen', 'unseen']);
});

test('a session that needs the user, was stopped or comes back from a reconnect takes its new place at once', () => {
  expect(shown(workedThenEnded('settled', { needsInput: true }))).toEqual(['needs', 'needs']);
  disposeSessionIndexes();
  expect(shown(workedThenEnded('stopped'))).toEqual(['unseen', 'unseen']);
  disposeSessionIndexes();
  const w = resumableLists(), list = w.lists.get('a')!.handlers;
  list.event({ kind: 'upsert', session: { ...w.summary('a'), status: 'running', revision: 2, latestTurn: { runId: 'r', state: 'running' } } }, 'c1'); frame();
  w.drop(); frame();
  expect(homeRowStatus(homeRow(w, 'a'))).toBe('working');
  w.open();
  w.projects.snapshot(w.projectRows, 'p2');
  w.lists.get('a')!.handlers.snapshot([{ ...w.summary('a'), revision: 3, updatedAt: 3 }], 'a3'); frame();
  expect(shown(w)).toEqual(['unseen', 'unseen']);
});

// Plan 2026-10-30-auto-archive, iPhone parity. Defects: an archived child under a live parent has no Archived row,
// so no way back, or children of an archived parent crowd the page while Home gains nothing.
test('Archived lists a child whose parent is still out, and only the parent of an archived tree', () => {
  const w = resumableLists();
  const child = (id: string, parentSessionId: string, archived: boolean): HostSessionSummary => ({ ...w.summary('a'), id, parentSessionId, archived });
  w.lists.get('a')!.handlers.snapshot([w.summary('a'), child('alone', 'a', true)], 'a2');
  w.lists.get('b')!.handlers.snapshot([{ ...w.summary('b'), archived: true, revision: 2 }, { ...child('below', 'b', true), projectId: 'b' }], 'b2');
  frame();
  expect(w.index.getRowItems(true).map(row => row.session.id).sort()).toEqual(['alone', 'b']);
  expect(w.index.getRowItems(false).map(row => row.session.id)).toEqual(['a']);
});

// Defect: an archived running session keeps the summary its row was made from, so Archived, which
// sorts by `updatedAt` and shows its age, lists it in the wrong place with a stale age.
test('an archived running session takes every upsert into its archived row', () => {
  const w = resumableLists();
  const running: HostSessionSummary = { ...w.summary('a'), archived: true, status: 'running', revision: 2, updatedAt: 100, latestTurn: { runId: 'r', state: 'running', dispatchedAt: 100 } };
  w.lists.get('a')!.handlers.event({ kind: 'upsert', session: running }, 'a1');
  w.lists.get('b')!.handlers.event({ kind: 'upsert', session: { ...w.summary('b'), archived: true, revision: 2, updatedAt: 150 } }, 'b1'); frame();
  const recent = () => [...w.index.getRowItems(true)].sort((x, y) => y.session.updatedAt - x.session.updatedAt).map(row => [row.session.id, row.session.updatedAt]);
  expect(recent()).toEqual([['b', 150], ['a', 100]]);
  w.lists.get('a')!.handlers.event({ kind: 'upsert', session: { ...running, revision: 3, updatedAt: 200, context: { used: 3, window: 100 } } }, 'a2'); frame();
  expect(recent()).toEqual([['a', 200], ['b', 150]]);
});

test('a reconnect whose project catalog is answered unchanged makes the index live again, as a catalog snapshot does', () => {
  const w = resumableLists();
  expect(w.index.isLive()).toBe(true);
  w.drop(); frame();
  expect(w.index.isLive()).toBe(false);
  w.open(); w.projects.unchanged!('projects', 'digest-1');
  for (const [id, list] of w.lists) list.handlers.snapshot({ kind: 'unchanged' }, `cursor-${id}`);
  frame();
  expect(w.index.getRowItems(false).every(row => row.fresh)).toBe(true);
  expect(w.index.isLive()).toBe(true);
});

test.each(['unchanged', 'snapshot'] as const)('a project catalog answered %s after its lists tells the listeners the index is live again', answer => {
  const w = resumableLists();
  w.drop(); frame();
  w.open();
  for (const [id, list] of w.lists) list.handlers.snapshot({ kind: 'unchanged' }, `cursor-${id}`);
  frame();
  expect(w.index.isLive()).toBe(false);
  let told = 0;
  w.index.subscribe(() => { told++; });
  if (answer === 'unchanged') w.projects.unchanged!('projects', 'digest-1');
  else w.projects.snapshot(w.projectRows.map(project => ({ ...project })), 'projects');
  frame();
  expect(w.index.isLive()).toBe(true);
  expect(told).toBeGreaterThan(0);
});

test('a machine that answers the reopened project catalog unchanged leaves the index live after its reconnect', async () => {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler, valueUnchanged: true });
  const catalogAnswers: string[] = [];
  const host: HostDataSource = Object.assign(Object.create(source) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => source.subscribe(topic, params, topic !== 'projects' ? handlers : {
      ...handlers,
      snapshot(value, cursor, digest) { catalogAnswers.push('snapshot'); handlers.snapshot(value, cursor, digest); },
      ...(handlers.unchanged ? { unchanged(cursor: string, digest: string) { catalogAnswers.push('unchanged'); handlers.unchanged!(cursor, digest); } } : {}),
    } as typeof handlers, options)) as HostDataSource['subscribe'],
  });
  serveMachines({ [demo]: host });
  await flush(scheduler);
  const index = getSessionIndex(demo);
  await flush(scheduler); frame();
  expect(index.isLive()).toBe(true);
  source.simulateReconnect();
  await flush(scheduler); frame();
  expect(catalogAnswers).toEqual(['snapshot', 'unchanged']);
  expect(index.isLive()).toBe(true);
});

test('a project whose own list is still the saved one prunes no saved transcript when the catalog arrives; its live list prunes only what it omits', () => {
  const transcript = (id: string): HostSession => ({
    app: 'minicode', projectId: 'a', revision: 1, status: 'idle', createdAt: 1, updatedAt: 1,
    session: { id, title: id, cwd: '/a', harness: 'claude', model: 'claude:opus-5-5', modelSettings: {}, runtimeMode: 'supervised', blocks: [] },
  });
  const row = (id: string): HostSessionSummary => ({ id, projectId: 'a', title: id, cwd: '/a', harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised', status: 'idle', revision: 1, createdAt: 1, updatedAt: 1 });
  machineCaches.lists.write(demo, { savedAt: 1, projects: [{ id: 'a', name: 'a', cwd: '/a' }], lists: { a: { summaries: [row('listed')], pinned: [], build: 'build' } } });
  machineCaches.flush();
  saveTranscript(demo, { session: transcript('newer') }, 2);
  saveTranscript(demo, { session: transcript('gone') }, 2);
  const w = resumableLists({ answered: false });
  w.projects.snapshot([{ id: 'a', name: 'a', cwd: '/a' }], 'projects'); frame();
  expect([!!readTranscript(demo, 'newer'), !!readTranscript(demo, 'gone')]).toEqual([true, true]);
  w.lists.get('a')!.handlers.snapshot([row('listed'), row('newer')], 'cursor-a'); frame();
  expect([!!readTranscript(demo, 'newer'), !!readTranscript(demo, 'gone')]).toEqual([true, false]);
});

test('unchanged project lists restore freshness after a drop without rewriting the home cache', () => {
  const w = resumableLists();
  const before = w.index.getSummary('a');
  expect(w.writes()).toBe(1);
  for (const list of w.lists.values()) expect(list.params.acceptUnchanged).toBe(true);
  w.drop(); frame();
  expect(w.index.getRowItems(false).every(row => !row.fresh)).toBe(true);
  w.open(); w.projects.snapshot(w.projectRows, 'projects');
  for (const [id, list] of w.lists) list.handlers.snapshot({ kind: 'unchanged' }, `cursor-${id}`);
  frame();
  expect(w.index.getRowItems(false).every(row => row.fresh)).toBe(true);
  expect(w.index.getSummary('a')).toBe(before);
  expect(w.index.getStatus().error).toBeUndefined();
  expect(w.writes()).toBe(1);
});

test.each(['rows', 'project name'] as const)('a reconnect saves changed %s once and unchanged answers write nothing', change => {
  const w = resumableLists();
  expect(w.writes()).toBe(1);
  w.drop(); w.open();
  const projects = change === 'project name' ? w.projectRows.map(row => row.id === 'a' ? { ...row, name: 'Renamed project' } : row) : w.projectRows;
  w.projects.snapshot(projects, 'projects-next');
  w.lists.get('a')!.handlers.snapshot(change === 'rows' ? [{ ...w.summary('a'), revision: 2, title: 'Renamed session' }] : { kind: 'unchanged' }, 'a-next');
  w.lists.get('b')!.handlers.snapshot({ kind: 'unchanged' }, 'cursor-b');
  expect(w.writes()).toBe(2);
  const saved = machineCaches.lists.read(demo)!;
  if (change === 'rows') expect(saved.lists.a!.summaries.find(row => row.id === 'a')?.title).toBe('Renamed session');
  else expect(saved.projects.find(row => row.id === 'a')?.name).toBe('Renamed project');
  w.projects.snapshot(projects, 'projects-next');
  w.lists.get('a')!.handlers.snapshot({ kind: 'unchanged' }, 'a-next');
  expect(w.writes()).toBe(2);
});

test('an environment_offline end resumes with its cursor, accepts unchanged and applies the next upsert', async () => {
  const w = resumableLists();
  w.drop();
  w.lists.get('a')!.handlers.end?.('environment_offline', 'cursor-a');
  await Promise.resolve();
  expect(w.index.getStatus().error).toBeUndefined();
  expect(w.index.isFresh('a')).toBe(false);
  w.open();
  const resumed = w.lists.get('a')!;
  expect(resumed.options?.cursor).toBe('cursor-a');
  resumed.handlers.snapshot({ kind: 'unchanged' }, 'cursor-a');
  expect(w.index.isFresh('a')).toBe(true);
  expect(w.index.getStatus().error).toBeUndefined();
  resumed.handlers.event({ kind: 'upsert', session: { ...w.summary('a'), revision: 2, title: 'After resume' } }, 'a-next');
  expect(w.index.getSummary('a')?.title).toBe('After resume');
});

test('an unknown list snapshot keeps rows read-only and restarts before accepting more events', () => {
  const w = resumableLists(), list = w.lists.get('a')!;
  const before = w.index.getSummary('a');
  list.handlers.snapshot({ kind: 'unknown' }, 'future');
  expect(list.restart).toHaveBeenCalledTimes(1);
  expect(w.index.getSummary('a')).toBe(before);
  expect(w.index.isFresh('a')).toBe(false);
  list.handlers.event({ kind: 'remove', sessionId: 'a' }, 'stale');
  expect(w.index.getSummary('a')).toBe(before);
  expect(w.writes()).toBe(1);
  list.handlers.snapshot([{ ...w.summary('a'), revision: 2, title: 'Recovered' }], 'recovered');
  expect(w.index.isFresh('a')).toBe(true);
  expect(w.index.getSummary('a')?.title).toBe('Recovered');
  expect(w.writes()).toBe(2);
});

// D62/D21: blank sessions (no latest turn) never reach home, archived rows stay in the index for the
// Archived page only. Defects: the filter dropped, or archived rows shown on home.
test('home lists sent sessions grouped in project order; archived rows only on the Archived page', async () => {
  const { scheduler, source } = await connected();
  const index = getSessionIndex(demo);
  await flush(scheduler);
  const blank = await source.call('sessions.create', { projectId: 'project-atlas', harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised' });
  await source.call('sessions.send', { sessionId: 'session-2', text: 'Go on' });
  await flush(scheduler);
  frame();
  const projects = index.getProjects().map(project => project.id);
  const items = index.selectHomeItems('projects', new Set(), '');
  expect(ids(items).sort()).toEqual(['session-10', 'session-11', 'session-2', 'session-3', 'session-4', 'session-5', 'session-6', 'session-7', 'session-8', 'session-rich']);
  expect(index.getSummary(blank.sessionId)).toBeDefined();
  const headers = items.filter(item => item.kind === 'header').map(item => item.kind === 'header' && item.projectId);
  expect(headers).toEqual([undefined, ...projects]);
  expect(items[0]).toMatchObject({ kind: 'header', group: 'pinned', pinned: true, counts: { total: 1 } });
  expect(items[2]).toMatchObject({ kind: 'header', machine: demo, projectId: 'project-atlas', counts: { total: 3 } });
  expect(ids(index.selectArchivedItems(''))).toEqual(['session-9']);
  // A selected project keeps its header under Pinned; collapsing a section drops its rows.
  const rich = index.getSummary('session-rich')!;
  expect(index.selectHomeItems('projects', new Set(), '', rich.projectId).map(item => item.kind)).toEqual(['header', 'row', 'header', 'row', 'row']);
  expect(ids(index.selectHomeItems('projects', new Set([projectGroupKey(demo, rich.projectId), projectGroupKey(demo, 'project-atlas')]), '')).sort()).toEqual(['session-11', 'session-2', 'session-5', 'session-8', 'session-rich']);
  const priority = index.selectHomeItems('priority', new Set(), '');
  expect(priority.filter(item => item.kind === 'header').map(item => item.title)).toEqual(['Pinned']);
  expect(ids(priority).slice(0, 2)).toEqual(['session-rich', 'session-2']);
  expect(ids(priority).sort()).toEqual(ids(items).sort());
});

// D21: message hits join the title matches for their query. Defect: hits ignored, so a session
// that matches only by its messages never shows.
test('rows named by message hits join the title matches', async () => {
  const { scheduler } = await connected();
  const index = getSessionIndex(demo);
  await flush(scheduler);
  frame();
  expect(ids(index.selectHomeItems('projects', new Set(), 'atlas')).sort()).toEqual(['session-10', 'session-4', 'session-7']);
  const merged = ids(index.selectHomeItems('projects', new Set(), 'atlas', undefined, new Set([feedKey(demo, 'session-rich')])));
  expect(merged).toContain('session-rich');
  expect(merged).toHaveLength(4);
});

test.each(['projects', 'priority'] as const)('search is flat in %s and title rank beats pinned content hits and collapsed sections', async view => {
  const { scheduler, source } = await connected();
  const index = getSessionIndex(demo);
  await flush(scheduler);
  const titles = new Map([
    ['session-rich', 'times-craft'], ['session-4', 'Improve Sessions and Add Extensions'],
    ['session-7', 'impro'], ['session-10', 'Please improve search'],
  ]);
  for (const [sessionId, title] of titles) await source.call('sessions.update', { projectId: index.getSummary(sessionId)!.projectId, sessionId, title });
  await flush(scheduler);
  frame();
  const collapsed = new Set(['pinned', ...index.getProjects().map(project => projectGroupKey(demo, project.id))]);
  const items = index.selectHomeItems(view, collapsed, 'impro', undefined, new Set([feedKey(demo, 'session-rich')]));
  expect(items.every(item => item.kind === 'row')).toBe(true);
  expect(ids(items)).toEqual(['session-7', 'session-4', 'session-10', 'session-rich']);
});

test('typing and search-state updates reuse normalized titles until a row changes', async () => {
  const { scheduler } = await connected();
  const index = getSessionIndex(demo);
  await flush(scheduler);
  frame();
  const normalize = jest.spyOn(String.prototype, 'normalize');
  try {
    index.selectHomeItems('priority', new Set(), 'pol');
    index.searchMessages('pol');
    frame();
    index.selectHomeItems('priority', new Set(), 'polish');
    expect(normalize.mock.contexts.filter(text => String(text) === 'Polish the session sidebar')).toHaveLength(1);
  } finally { normalize.mockRestore(); }
});

// Perf test 3 (PC-3): a reconnect re-snapshots every list. Defect: snapshot application drops row
// identity, so every memoized row re-renders.
test('a re-snapshot with equal revisions keeps every row object; an upsert replaces only its row', async () => {
  const { scheduler, source } = await connected();
  const index = getSessionIndex(demo);
  await flush(scheduler);
  await source.call('sessions.send', { sessionId: 'session-2', text: 'Go on' });
  await flush(scheduler);
  frame();
  const before = index.selectHomeItems('projects', new Set(), '');
  source.simulateReconnect();
  await flush(scheduler);
  frame();
  const after = index.selectHomeItems('projects', new Set(), '');
  expect(after).not.toBe(before);
  expect(rows(after).map(item => item.session)).toEqual(rows(before).map(item => item.session));
  rows(after).forEach((item, position) => { expect(item).toBe(rows(before)[position]); });
  await source.call('sessions.update', { projectId: index.getSummary('session-2')!.projectId, sessionId: 'session-2', title: 'Renamed' });
  await flush(scheduler);
  frame();
  const renamed = rows(index.selectHomeItems('projects', new Set(), ''));
  expect(renamed.find(item => item.session.id === 'session-2')!.session.title).toBe('Renamed');
  expect(renamed.find(item => item.session.id === 'session-rich')).toBe(rows(before).find(item => item.session.id === 'session-rich'));
});

// Perf test 2's store half (PC-4). Defect: listeners run per wire event.
test('upserts from several projects notify once, on the next frame', async () => {
  const { scheduler, source } = await connected();
  const index = getSessionIndex(demo);
  await flush(scheduler);
  frame();
  const listener = jest.fn();
  index.subscribe(listener);
  const version = index.getVersion();
  for (const sessionId of ['session-2', 'session-3', 'session-4']) await source.call('pins.set', { sessionId, pinned: true });
  await flush(scheduler);
  expect(new Set(['session-2', 'session-3', 'session-4'].map(id => index.getSummary(id)!.projectId)).size).toBe(3);
  expect(listener).not.toHaveBeenCalled();
  frame();
  expect(listener).toHaveBeenCalledTimes(1);
  expect(index.getVersion()).toBe(version + 1);
});

// Perf test 12 (PC-15, I-D3): list subscriptions live with the machine, not with screens. Defects:
// a screen owns them (closed when Chat opens), another machine's index closes this one, or a
// released index keeps its lists.
test('project subscriptions survive chats and other machines, and close with their last holder', async () => {
  const { scheduler, open } = await connected();
  const index = getSessionIndex(demo);
  await flush(scheduler);
  const projects = index.getProjects().length;
  expect(projects).toBeGreaterThan(1);
  expect(open('sessions.list')).toBe(projects);
  const release = acquireSession(demo, 'session-rich');
  await flush(scheduler);
  expect(getSessionIndex(demo)).toBe(index);
  release();
  await flush(scheduler);
  expect(open('sessions.list')).toBe(projects);
  expect(open('session')).toBe(0);
  const releaseRemote = holdSessionIndex(remote);
  const other = getSessionIndex(remote);
  await flush(scheduler);
  const remoteProjects = other.getProjects().length;
  expect(remoteProjects).toBeGreaterThan(0);
  expect(open('sessions.list')).toBe(projects + remoteProjects);
  const releaseDemo = holdSessionIndex(demo);
  releaseRemote();
  expect(open('sessions.list')).toBe(projects);
  releaseDemo();
  expect(open('sessions.list')).toBe(0);
});

// PC-12: rows are read-only until their project's snapshot is fresh in this connection. Defect:
// freshness survives a disconnect, so a command could start from a stale row.
test('a project is fresh only between its snapshot and the next disconnect', async () => {
  const { scheduler, source } = await connected();
  const index = getSessionIndex(demo);
  const projectId = index.getProjects()[0]?.id;
  expect(projectId).toBeUndefined();
  await flush(scheduler);
  const first = index.getProjects()[0].id;
  expect(index.isFresh(first)).toBe(true);
  source.simulateReconnect();
  expect(index.isFresh(first)).toBe(false);
  frame();
  expect(rows(index.selectHomeItems('projects', new Set(), '')).every(item => !item.fresh)).toBe(true);
  await flush(scheduler);
  frame();
  expect(index.isFresh(first)).toBe(true);
  expect(rows(index.selectHomeItems('projects', new Set(), '')).every(item => item.fresh)).toBe(true);
});

// Perf test 6 (D43). Defects: a call per keystroke, an earlier call left running, or a late answer
// for an older query overwriting the newer one.
test('message search debounces, aborts the previous call and drops its late answer', async () => {
  const pending: { params: { query: string }; signal?: AbortSignal; resolve: (value: SessionSearchResult) => void }[] = [];
  const stub: HostDataSource['call'] = (method, params, options) => {
    if (method !== 'sessions.search') return source.call(method, params, options);
    return new Promise(resolve => { pending.push({ params: params as { query: string }, signal: options?.signal, resolve: resolve as (value: SessionSearchResult) => void }); });
  };
  let source!: Mock;
  const setup = await connected('demo', (method, params, options) => stub(method, params, options));
  source = setup.source;
  const index = getSessionIndex(demo);
  await flush(setup.scheduler);
  const hit = (query: string) => ({ hits: [{ kind: 'message' as const, sessionId: 'session-rich', cwd: '/x', harness: 'claude', title: 'T', preview: query, updatedAt: 1, blockId: 'b' }, { kind: 'conversation' as const, sessionId: 'session-2', cwd: '/x', harness: 'claude', title: query, preview: '', updatedAt: 1 }], truncated: false });
  index.searchMessages('a');
  jest.advanceTimersByTime(100);
  index.searchMessages('ab');
  jest.advanceTimersByTime(100);
  index.searchMessages('abc');
  jest.advanceTimersByTime(SEARCH_DEBOUNCE_MS - 1);
  expect(pending).toHaveLength(0);
  expect(index.getSearch()).toMatchObject({ query: 'abc', status: 'waiting' });
  // Title filtering needs no call.
  index.selectHomeItems('projects', new Set(), 'Polish');
  jest.advanceTimersByTime(1);
  expect(pending.map(call => call.params.query)).toEqual(['abc']);
  expect(index.getSearch().status).toBe('loading');
  index.searchMessages('abcd');
  expect(pending[0].signal?.aborted).toBe(true);
  jest.advanceTimersByTime(SEARCH_DEBOUNCE_MS);
  expect(pending.map(call => call.params.query)).toEqual(['abc', 'abcd']);
  pending[1].resolve(hit('abcd'));
  await flush(setup.scheduler);
  pending[0].resolve(hit('abc'));
  await flush(setup.scheduler);
  expect(index.getSearch()).toMatchObject({ query: 'abcd', status: 'ready', truncated: false });
  expect(index.getSearch().hits.map(item => item.preview)).toEqual(['abcd']);
  index.searchMessages('');
  expect(index.getSearch()).toMatchObject({ status: 'idle', hits: [] });
});

// R3: Add a project. Defect: the folder opens but its sessions are never subscribed.
test('adding a project opens it on the machine and subscribes its sessions', async () => {
  const { scheduler, open } = await connected();
  const index = getSessionIndex(demo);
  await flush(scheduler);
  const before = open('sessions.list');
  const project: HostProject = await index.addProject('/Users/demo/new-folder');
  expect(index.getProjects().map(item => item.id)).toContain(project.id);
  expect(open('sessions.list')).toBe(before + 1);
  expect(index.isFresh(project.id)).toBe(false);
  await flush(scheduler);
  expect(index.isFresh(project.id)).toBe(true);
  expect(await index.addProject('/Users/demo/new-folder')).toEqual(project);
  expect(open('sessions.list')).toBe(before + 1);
});

// Plan D8/D9: a folder the machine registered for an agent's work. Defects: it shows as a project
// choice or heads a Home or Archived group, its root sessions vanish, or Add forks a second project.
test("a folder registered for work lists no project, keeps its sessions without a header, and Add lists it under its id", async () => {
  const { scheduler, source, calls, open } = await connected();
  const index = getSessionIndex(demo);
  await flush(scheduler);
  const work = await source.call('projects.open', { cwd: '/tmp/agent-work' });
  const live = await source.call('sessions.create', { projectId: work.id, harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised', initialMessage: { text: 'Build it' } });
  const shelved = await source.call('sessions.create', { projectId: work.id, harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised', initialMessage: { text: 'Old work' } });
  await flush(scheduler);
  await source.call('sessions.update', { projectId: work.id, sessionId: shelved.sessionId, archived: true, stopWorking: true });
  await flush(scheduler);
  frame();
  expect(index.getProjects().find(item => item.id === work.id)).toMatchObject({ unlisted: true });
  expect(index.getListedProjects().map(item => item.id)).not.toContain(work.id);
  const headers = (items: readonly HomeItem[]) => items.flatMap(item => item.kind === 'header' ? [item.projectId] : []);
  const grouped = index.selectHomeItems('projects', new Set(), '');
  expect(headers(grouped)).not.toContain(work.id);
  // Pinned first, then the rows no header claims, then the project groups (plan D16).
  const shape = grouped.map(item => item.kind === 'header' ? (item.pinned ? 'Pinned' : 'project') : item.session.id === live.sessionId ? 'live' : item.session.pinned ? 'pin' : 'row');
  expect(shape.slice(0, shape.indexOf('project'))).toEqual(['Pinned', ...shape.filter(entry => entry === 'pin'), 'live']);
  expect(new Set(ids(grouped)).size).toBe(ids(grouped).length);
  expect(ids(index.selectHomeItems('priority', new Set(), ''))).toContain(live.sessionId);
  const archived = index.selectArchivedItems('');
  expect(headers(archived)).not.toContain(work.id);
  expect(ids(archived)).toContain(shelved.sessionId);
  const lists = open('sessions.list');

  const added = await index.addProject('/tmp/agent-work');
  expect(added).toEqual({ id: work.id, cwd: '/tmp/agent-work', name: 'agent-work' });
  expect(calls.filter(call => call.method === 'projects.add')).toEqual([{ method: 'projects.add', params: { cwd: '/tmp/agent-work' } }]);
  expect(index.getListedProjects().map(item => item.id)).toContain(work.id);
  await flush(scheduler);
  frame();
  expect(index.getProjects().filter(item => item.cwd === '/tmp/agent-work')).toEqual([added]);
  expect(headers(index.selectHomeItems('projects', new Set(), ''))).toContain(work.id);
  // Pinned rows show whatever the scope.
  expect(ids(index.selectHomeItems('projects', new Set(), '', work.id)).filter(id => !index.getSummary(id)?.pinned)).toEqual([live.sessionId]);
  expect(open('sessions.list')).toBe(lists);
});

// Plan Task 1.2. Defects: the Add answer waits for the topic, so the folder is missing from the
// choices, or a topic item that left before the Add committed makes it a second project.
test('an Add answer lists the folder at once and later topic items keep it one project', async () => {
  const w = resumableLists();
  w.projects.event([{ ...w.projectRows[0]!, unlisted: true }, w.projectRows[1]!], 'p1');
  frame();
  expect(w.index.getListedProjects().map(item => item.id)).toEqual(['b']);
  const call = w.source.call.bind(w.source);
  w.source.call = ((method, params, options) => method === 'projects.add' ? Promise.resolve({ ...w.projectRows[0]! }) : call(method, params, options)) as typeof w.source.call;
  await w.index.addProject('/a');
  expect(w.index.getListedProjects().map(item => item.id)).toEqual(['a', 'b']);
  w.projects.event([{ ...w.projectRows[0]! }, w.projectRows[1]!], 'p2');
  frame();
  expect(w.index.getProjects()).toEqual(w.projectRows);
  expect(w.index.getListedProjects().map(item => item.id)).toEqual(['a', 'b']);
  expect(w.index.getRowItems(false).map(row => row.session.id)).toEqual(['a', 'b']);
});

// D237: an agent's row stands in its parent's chat, and the parent's row speaks for its agents.
// Defects: a child shows on Home, a parent whose grandchild waits stays in Working or uncounted,
// its waiting line names nothing, or its count of running agents misses one or counts a waiting one.
test("Home hides agents and marks a parent whose grandchild waits as Needs you, counted in its project", async () => {
  const { scheduler, source } = await connected('agents');
  const index = getSessionIndex(demo);
  await flush(scheduler);
  frame();
  const agents = ['agent-token-fixer', 'agent-docs-updater', 'agent-test-writer', 'agent-fixture-builder'];
  expect(ids(index.selectHomeItems('projects', new Set(), '')).filter(id => agents.includes(id))).toEqual([]);
  expect(rows(index.selectHomeItems('priority', new Set(), '')).find(item => item.session.id === 'agent-parent')).toMatchObject({ agentsRunning: 1 });
  // The docs updater's approval resolves; only the grandchild's question still waits.
  await source.call('sessions.approve', { sessionId: 'agent-docs-updater', runId: 'run-agent-docs-updater', requestId: 'agent-docs-updater/approval', decision: 'allow' });
  await flush(scheduler);
  frame();
  const items = index.selectHomeItems('priority', new Set(), '');
  const parent = rows(items).find(item => item.session.id === 'agent-parent');
  expect(parent).toMatchObject({ status: 'needs', waiting: 'Token fixer › Fixture builder · Fixture format', agentsRunning: 2 });
  expect(items.filter(item => item.kind === 'header').every(item => item.pinned)).toBe(true);
  const projects = index.selectHomeItems('projects', new Set(), '');
  const atlas = projects.find(item => item.kind === 'header' && item.projectId === 'project-atlas');
  expect(atlas?.kind === 'header' && atlas.counts.needs).toBeGreaterThanOrEqual(1);
});

// D237 Operator on Home. Defects: a session the Operator drives leaves Home, the Operator row does
// not go red while it waits, or its watch outlives the row.
test("an Operator's row speaks for the sessions it drives, which stay on Home, and its watch ends with the row", async () => {
  const { scheduler, source, open } = await connected('agents');
  const index = getSessionIndex(demo);
  await flush(scheduler);
  frame();
  expect(open('agents.watching')).toBe(1);
  expect(index.getWatched('agent-operator')).toEqual(['session-rich']);
  const home = index.selectHomeItems('projects', new Set(), '');
  expect(ids(home)).toContain('session-rich');
  expect(rows(home).find(item => item.session.id === 'agent-operator')).toMatchObject({ status: 'needs', waiting: 'Polish the session sidebar · Run pnpm check' });
  await source.call('sessions.delete', { projectId: 'project-notes', sessionId: 'agent-operator' });
  await flush(scheduler);
  frame();
  expect(open('agents.watching')).toBe(0);
  expect(index.getWatched('agent-operator')).toEqual([]);
});

/** Each machine's projects and session rows as fixed lists; `topics` records every subscription by machine. */
function servedLists(machines: Record<string, { projects: HostProject[]; rows: HostSessionSummary[] }>) {
  const scheduler = createManualScheduler(), source = createMockHost({ scenario: 'empty', scheduler });
  scheduler.advance(0);
  const topics: string[] = [];
  const lists = new Map<string, SubscriptionHandlers<'sessions.list'>>();
  serveMachines(Object.fromEntries(Object.entries(machines).map(([machine, { projects, rows }]) => [machine, Object.assign(Object.create(source) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => {
      topics.push(`${machine} ${topic}`);
      if (topic === 'projects') queueMicrotask(() => (handlers as SubscriptionHandlers<'projects'>).snapshot(projects, 'projects'));
      else if (topic === 'sessions.list') {
        const { projectId } = params as TopicParams<'sessions.list'>;
        const list = handlers as SubscriptionHandlers<'sessions.list'>;
        lists.set(`${machine} ${projectId}`, list);
        queueMicrotask(() => list.snapshot(rows.filter(row => row.projectId === projectId), projectId));
      } else return source.subscribe(topic, params, handlers, options);
      return { close() {}, restart() {}, input() {} };
    }) as HostDataSource['subscribe'],
  })])));
  const opened = (machine: string, topic: TopicName) => topics.filter(entry => entry === `${machine} ${topic}`).length;
  return { scheduler, lists, opened };
}
const listed = (id: string, projectId: string, extra: Partial<HostSessionSummary> = {}): HostSessionSummary => ({
  id, projectId, title: id, cwd: `/${projectId}`, harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised', status: 'idle', revision: 1, createdAt: 1, updatedAt: 1, latestTurn: { runId: id, state: 'settled' }, ...extra,
});
/**
 * `parent` in `home` beside `history` ordinary roots, each with a settled agent in the `past`
 * project; `parent`'s agent works in `foreign`, and that agent's agents in `deep`: one runs, one asks.
 */
function attachedAcrossProjects(history: number, asking = true) {
  const projects: HostProject[] = ['home', 'past', 'foreign', 'deep'].map(id => ({ id, name: id, cwd: `/${id}` }));
  const roots = Array.from({ length: history }, (_, at) => `root-${at}`);
  const rows = [
    listed('parent', 'home'), ...roots.map(id => listed(id, 'home')), ...roots.map(id => listed(`${id}-agent`, 'past', { parentSessionId: id })),
    listed('child', 'foreign', { title: 'Researcher', parentSessionId: 'parent' }),
    listed('worker', 'deep', { title: 'Worker', parentSessionId: 'child', status: 'running', latestTurn: { runId: 'worker', state: 'running' } }),
    listed('asker', 'deep', { title: 'Asker', parentSessionId: 'child', ...asking ? { status: 'running' as const, needsInput: true, attention: { kind: 'question' as const, title: 'Format' } } : {} }),
  ];
  return { projects, rows };
}

// R1, R2 of the agent activity plan on iOS, where each machine's index lists every project.
// Defects: an agent in another project, or below one, leaves its root's dot and count;
// the parent's own row reads busy; or discovery opens a watch or a session per
// historical root, so subscriptions grow with history.
test.each([40, 400])("agents across projects reach their root's row once, without a subscription per past root (%i roots)", async history => {
  const { scheduler, lists, opened } = servedLists({ [demo]: attachedAcrossProjects(history) });
  const index = getSessionIndex(demo);
  await flush(scheduler);
  frame();
  const items = index.selectHomeItems('projects', new Set(), '');
  expect(ids(items).filter(id => !id.startsWith('root-'))).toEqual(['parent']);
  expect(rows(items).find(item => item.session.id === 'parent')).toMatchObject({ status: 'needs', waiting: 'Researcher › Asker · Format', session: { status: 'idle' } });
  const home = items.find(item => item.kind === 'header' && item.projectId === 'home');
  expect(home?.kind === 'header' && home.counts).toEqual({ total: history + 1, needs: 1, working: 0, done: history });
  expect([opened(demo, 'projects'), opened(demo, 'sessions.list'), opened(demo, 'agents.watching'), opened(demo, 'session')]).toEqual([1, 4, 0, 0]);

  lists.get(`${demo} deep`)!.event({ kind: 'upsert', session: listed('asker', 'deep', { title: 'Asker', parentSessionId: 'child', revision: 2 }) }, 'deep-2');
  frame();
  expect(rows(index.selectHomeItems('projects', new Set(), '')).find(item => item.session.id === 'parent')).toMatchObject({ status: 'working', session: { status: 'idle' } });
  lists.get(`${demo} deep`)!.event({ kind: 'upsert', session: listed('worker', 'deep', { title: 'Worker', parentSessionId: 'child', revision: 2 }) }, 'deep-3');
  frame();
  expect(shown({ index }, 'parent')).toEqual(['unseen', 'working']);
  jest.advanceTimersByTime(WORK_SETTLE_MS + 16);
  const settled = rows(index.selectHomeItems('projects', new Set(), '')).find(item => item.session.id === 'parent');
  expect(settled?.status).toBeUndefined();
  expect(settled?.heldPlace).toBeUndefined();
  expect(settled?.waiting).toBeUndefined();
  expect(opened(demo, 'agents.watching') + opened(demo, 'session')).toBe(0);
});

// Owner's reports 2026-10-22 and 2026-11-03: a scout working in another listed project stood beside
// its parent. Defects: an agent keeps a row of its own in any list, or hiding it drops it from
// "1 working" on its parent.
test("a scout in another project counts only in its parent's row, in every list", async () => {
  const projects: HostProject[] = ['home', 'dump'].map(id => ({ id, name: id, cwd: `/${id}` }));
  const { scheduler } = servedLists({ [demo]: { projects, rows: [
    listed('lead', 'home'),
    listed('scout', 'dump', { parentSessionId: 'lead', status: 'running', latestTurn: { runId: 'scout', state: 'running' } }),
  ] } });
  const index = getSessionIndex(demo);
  await flush(scheduler);
  frame();
  expect(rows(index.selectHomeItems('priority', new Set(), ''))).toEqual([expect.objectContaining({ session: expect.objectContaining({ id: 'lead' }), status: 'working', agentsRunning: 1 })]);
  expect(ids(index.selectHomeItems('projects', new Set(), ''))).toEqual(['lead']);
  expect(ids(index.selectHomeItems('projects', new Set(), '', 'dump'))).toEqual([]);
  expect(ids(index.selectHomeItems('projects', new Set(), '', 'home'))).toEqual(['lead']);
});

test("an idle parent and one in its Undo window both read working with their running agents' count, not their own status", async () => {
  const projects: HostProject[] = [{ id: 'home', name: 'home', cwd: '/home' }];
  const running = { status: 'running' as const, latestTurn: { runId: 'run', state: 'running' as const } };
  const { scheduler } = servedLists({ [demo]: { projects, rows: [
    listed('idle-lead', 'home'),
    listed('idle-a', 'home', { parentSessionId: 'idle-lead', ...running }),
    listed('idle-b', 'home', { parentSessionId: 'idle-lead', ...running }),
    listed('sending-lead', 'home', { sending: true }),
    listed('sending-a', 'home', { parentSessionId: 'sending-lead', ...running }),
    listed('sending-b', 'home', { parentSessionId: 'sending-lead', ...running }),
  ] } });
  const index = getSessionIndex(demo);
  await flush(scheduler);
  frame();
  const home = rows(index.selectHomeItems('priority', new Set(), ''));
  for (const lead of ['idle-lead', 'sending-lead']) {
    expect([lead, home.find(item => item.session.id === lead)]).toEqual([lead, expect.objectContaining({ status: 'working', agentsRunning: 2 })]);
  }
});

// Defect: the flat rule catches a detached Operator session, which has no parent and is its own row.
test('a detached Operator session in another project keeps its row in the Priority list', async () => {
  const projects: HostProject[] = ['home', 'dump'].map(id => ({ id, name: id, cwd: `/${id}` }));
  const { scheduler } = servedLists({ [demo]: { projects, rows: [listed('operator', 'home', { agentMode: 'operator' }), listed('detached', 'dump')] } });
  const index = getSessionIndex(demo);
  await flush(scheduler);
  frame();
  expect(ids(index.selectHomeItems('priority', new Set(), '')).sort()).toEqual(['detached', 'operator']);
});

// Search reads the same rows as its list. Defect: a title hit brings a nested agent back as a row.
test('search follows the list it filters', async () => {
  const { scheduler } = servedLists({ [demo]: attachedAcrossProjects(1) });
  const index = getSessionIndex(demo);
  await flush(scheduler);
  frame();
  expect(ids(index.selectHomeItems('priority', new Set(), 'Researcher'))).toEqual([]);
  expect(ids(index.selectHomeItems('projects', new Set(), 'Researcher'))).toEqual([]);
  expect(ids(index.selectHomeItems('projects', new Set(), 'Researcher', 'foreign'))).toEqual([]);
});

// Defect: hiding every session with a parent id loses one whose parent is gone, so it vanishes. An
// agent of a session in a put-away project goes away with it (owner ruling 2026-11-03).
test('in the Priority list an agent stands on its own only when no ancestor exists', async () => {
  const projects: HostProject[] = [...['home', 'foreign'].map(id => ({ id, name: id, cwd: `/${id}` })), { id: 'shelved', name: 'shelved', cwd: '/shelved', archived: true }];
  const { scheduler } = servedLists({ [demo]: { projects, rows: [
    listed('parent', 'home'),
    listed('middle', 'home', { parentSessionId: 'parent' }),
    listed('below-middle', 'foreign', { parentSessionId: 'middle' }),
    listed('orphan', 'foreign', { parentSessionId: 'deleted' }),
    listed('below-orphan', 'home', { parentSessionId: 'orphan' }),
    listed('put-away', 'shelved'),
    listed('below-put-away', 'foreign', { parentSessionId: 'put-away' }),
  ] } });
  const index = getSessionIndex(demo);
  await flush(scheduler);
  frame();
  expect(ids(index.selectHomeItems('priority', new Set(), '')).sort()).toEqual(['orphan', 'parent']);
});

// Root E36 with D237. Defect: two machines with the same session ids share an agent's state.
test("the same ids on two machines keep each machine's agents to its own rows", async () => {
  const { scheduler } = servedLists({ [demo]: attachedAcrossProjects(1), [remote]: attachedAcrossProjects(1, false) });
  const release = holdSessionIndex(remote);
  const parentOf = (machine: string) => rows(getSessionIndex(machine).selectHomeItems('projects', new Set(), '')).find(item => item.session.id === 'parent');
  getSessionIndex(demo);
  getSessionIndex(remote);
  await flush(scheduler);
  frame();
  expect(parentOf(demo)).toMatchObject({ machine: demo, status: 'needs', waiting: 'Researcher › Asker · Format' });
  expect(parentOf(remote)).toMatchObject({ machine: remote, status: 'working' });
  expect(parentOf(remote)?.waiting).toBeUndefined();
  release();
});

test('a project Add receipt survives unrelated row events until the next authoritative catalog', async () => {
  const w = resumableLists();
  const call = jest.spyOn(w.source, 'call').mockResolvedValueOnce({ ...w.projectRows[0]!, label: 'Added' } as never);
  try {
    await w.index.addProject('/a');
    expect(w.index.getProjects().find(project => project.id === 'a')?.label).toBe('Added');
    w.lists.get('b')!.handlers.event({ kind: 'upsert', session: { ...w.summary('b'), revision: 2 } }, 'b2');
    expect(w.index.getProjects().find(project => project.id === 'a')?.label).toBe('Added');
    w.projects.snapshot(w.projectRows, 'authoritative');
    expect(w.index.getProjects().find(project => project.id === 'a')?.label).toBeUndefined();
  } finally { call.mockRestore(); }
});

const silent: HostDataSource = {
  status: { kind: 'connecting' }, onStatus: () => () => {}, call: () => new Promise(() => {}), read: () => new Promise(() => {}),
  subscribe: () => ({ close() {}, restart() {}, input() {} }), onClientRequest: () => () => {},
  outbox: [], onOutbox: () => () => {}, retry: async () => {},
};
const listFile = () => fakeFileSystem.files().find(uri => /\/lists\/[0-9a-f]{8}\.json$/.test(uri));

test('saved lists draw Home with a daemon that never answers, every row read-only', () => {
  const project: HostProject = { id: 'project-a', name: 'alpha', cwd: '/synthetic/alpha' };
  const summary: HostSessionSummary = { id: 'cached-1', projectId: project.id, title: 'From the cache', cwd: project.cwd, harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised', status: 'idle', revision: 3, createdAt: 1, updatedAt: 2, latestTurn: { runId: 'run', state: 'settled' } };
  machineCaches.lists.write(demo, { savedAt: 5, projects: [project], lists: { [project.id]: { summaries: [summary], pinned: [], build: 'build' } } });
  machineCaches.flush(); machineCaches.dropMemory();
  serveMachines({ [demo]: silent });
  const index = getSessionIndex(demo);
  expect(index.selectHomeItems('projects', new Set(), '')).toEqual([
    expect.objectContaining({ kind: 'header', projectId: project.id, title: 'alpha' }),
    expect.objectContaining({ kind: 'row', key: `${demo}\nproject-a:cached-1`, machine: demo, fresh: false, session: expect.objectContaining({ title: 'From the cache' }) }),
  ]);
  expect(index.isFresh(project.id)).toBe(false);
  expect(index.getStatus()).toEqual({ loaded: false });
});

test('a streaming burst of list events reaches disk once, with the latest rows, when the lists are flushed', async () => {
  const scheduler = createManualScheduler(), source = createMockHost({ scenario: 'demo', scheduler });
  serveMachines({ [demo]: source });
  await flush(scheduler);
  const index = getSessionIndex(demo);
  await flush(scheduler);
  const moves = () => fakeFileSystem.operations().filter(operation => operation.op === 'move' && /\/lists\//.test(operation.to ?? '')).length;
  const rich = index.getSummary('session-rich')!;
  for (let delta = 0; delta < 50; delta++) await source.call('sessions.update', { projectId: rich.projectId, sessionId: rich.id, title: `Rich ${delta}` });
  await flush(scheduler); frame();
  expect(moves()).toBe(0);
  machineCaches.flush();
  expect(moves()).toBe(1);
  machineCaches.dropMemory();
  expect(machineCaches.lists.read(demo)!.lists[rich.projectId]!.summaries.find(row => row.id === rich.id)!.revision).toBe(index.getSummary(rich.id)!.revision);
});

test('the saved lists hold daemon data only: no drafts, outbox, operations or command ids', async () => {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'stress', scheduler });
  serveMachines({ [demo]: source });
  await flush(scheduler);
  const client = new ClientCommands();
  client.edit(draftKey(demo, { sessionId: 'session-rich' }), 'unsent words');
  void client.execute(`${demo}:send:session-rich`, 'sessions.send', { sessionId: 'session-rich', text: 'unsent words' }, { machine: demo });
  expect(source.outbox.length).toBeGreaterThan(0);
  getSessionIndex(demo);
  await flush(scheduler);
  machineCaches.flush();
  const text = fakeFileSystem.readText(listFile()!)!;
  const keys = new Set<string>();
  JSON.parse(text, (key, value) => { keys.add(key); return value; });
  for (const forbidden of ['drafts', 'outbox', 'operations', 'outboxRetries', 'commandId']) expect(keys).not.toContain(forbidden);
  expect(text).not.toContain('unsent words');
  expect(text).not.toContain('uncertain-demo');
  client.dispose();
});

test('openAsk changes at the same revision replace the reused row', () => {
  const w = resumableLists();
  const list = w.lists.get('a')!.handlers;
  const asking: HostSessionSummary = { ...w.summary('a'), openAsk: { kind: 'question', title: 'Ship it?' } };
  list.event({ kind: 'upsert', session: asking }, 'a1'); frame();
  expect(w.index.getSummary('a')?.openAsk).toEqual({ kind: 'question', title: 'Ship it?' });
  list.event({ kind: 'upsert', session: { ...w.summary('a'), openAsk: null } }, 'a2'); frame();
  expect(w.index.getSummary('a')?.openAsk).toBeNull();
});

test('archiving an Operator session releases its agents.watching subscription', async () => {
  const { scheduler, source, open } = await connected('agents');
  getSessionIndex(demo);
  await flush(scheduler); frame();
  expect(open('agents.watching')).toBe(1);
  await source.call('sessions.update', { projectId: 'project-notes', sessionId: 'agent-operator', archived: true, stopWorking: true });
  await flush(scheduler); frame();
  expect(open('agents.watching')).toBe(0);
});

test('updating one project skips pruning unchanged projects', () => {
  const w = resumableLists();
  const prune = jest.spyOn(transcriptCache, 'pruneTranscripts');
  try {
    w.lists.get('b')!.handlers.event({ kind: 'upsert', session: { ...w.summary('b'), revision: 2, title: 'Updated B' } }, 'b2');
    frame();
    expect(prune.mock.calls.map(call => call[1])).toEqual(['b']);
  } finally { prune.mockRestore(); }
});
