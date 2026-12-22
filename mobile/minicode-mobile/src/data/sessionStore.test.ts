import { act, renderHook } from '@testing-library/react-native';
import { configureHost, type HostDataSource, type SubscribeOptions, type SubscriptionHandlers } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { Block, HostSession, TopicName } from '@minicode/protocol';
import { retained } from '../app/types';
import { groupTurns, type Turn } from '../chat/turns';
import { splitReply } from '@minicode/ui-native';
import { serveMachines } from '../testing/machines';
import { nativeClient } from './clientRuntime';
import { saveTranscript } from './transcriptCache';
import { acquireSession, CLOSED_SESSIONS, disposeSessionStore, followSession, INITIAL_SESSION_WINDOW_TURNS, loadOlderSession, PREFETCH_SESSION_WINDOW_TURNS, prefetchSession, sessionState, useSessionSelector, warmSession } from './sessionStore';

const demo = 'mock-local';
const remote = 'mock-remote';
type Mock = ReturnType<typeof createMockHost>;
function decorated(source: Mock) {
  const open = new Map<TopicName, number>();
  const subscribes: { topic: TopicName; params: unknown; options?: SubscribeOptions }[] = [];
  const host: HostDataSource = Object.assign(Object.create(source) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => {
      subscribes.push({ topic, params, options });
      open.set(topic, (open.get(topic) ?? 0) + 1);
      const subscription = source.subscribe(topic, params, handlers, options);
      let closed = false;
      return { ...subscription, close() { if (!closed) { closed = true; open.set(topic, open.get(topic)! - 1); } subscription.close(); } };
    }) as HostDataSource['subscribe'],
  });
  return { host, open: (topic: TopicName) => open.get(topic) ?? 0, subscribes };
}
async function flush(scheduler: ReturnType<typeof createManualScheduler>, ms = 0) {
  for (let round = 0; round < 8; round++) { scheduler.advance(ms); await Promise.resolve(); await Promise.resolve(); }
}
async function connected() {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  const counted = decorated(source);
  configureHost(counted.host);
  await flush(scheduler);
  return { scheduler, source, ...counted };
}
const session = (machineKey: string, id: string) => retained(sessionState(machineKey, id));

beforeEach(() => { jest.useFakeTimers(); });
afterEach(() => { disposeSessionStore(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

// Perf test 11 (D46, PC-15). Defects: two holders each subscribe, a released session leaks
// its subscription, a reopen re-downloads the transcript instead of resuming, or the cache grows
// without bound.
test('one ref-counted subscription per session; release keeps it among five closed sessions and a reopen resumes with the cursor', async () => {
  const { scheduler, source, open, subscribes } = await connected();
  const chat = acquireSession(demo, 'session-rich');
  const other = acquireSession(demo, 'session-rich');
  expect(open('session')).toBe(1);
  await flush(scheduler);
  const loaded = session(demo, 'session-rich')!;
  expect(loaded.session.blocks?.length).toBeGreaterThan(10);
  chat(); chat();
  expect(open('session')).toBe(1);
  other();
  expect(open('session')).toBe(0);
  expect(session(demo, 'session-rich')).toBe(loaded);
  // A change while closed arrives as a delta on resume; unchanged blocks keep their objects.
  await source.call('sessions.update', { projectId: loaded.projectId, sessionId: 'session-rich', title: 'Renamed while closed' });
  await flush(scheduler);
  const reopen = acquireSession(demo, 'session-rich');
  expect(session(demo, 'session-rich')).toBe(loaded);
  expect(subscribes[subscribes.length - 1]).toMatchObject({ topic: 'session', options: { cursor: expect.any(String) } });
  await flush(scheduler);
  const resumed = session(demo, 'session-rich')!;
  expect(resumed.session.title).toBe('Renamed while closed');
  expect(resumed.session.blocks).toEqual(loaded.session.blocks);
  resumed.session.blocks!.forEach((block, position) => { expect(block).toBe(loaded.session.blocks![position]); });
  reopen();
  const others = ['session-2', 'session-3', 'session-4', 'session-5', 'session-6'];
  for (const id of others) {
    const release = acquireSession(demo, id);
    await flush(scheduler);
    release();
  }
  expect(CLOSED_SESSIONS).toBe(5);
  expect(sessionState(demo, 'session-rich')).toEqual({ kind: 'loading' });
  for (const id of others) expect(session(demo, id)?.session.id).toBe(id);
  expect(open('session')).toBe(0);
});

// Decision "Row status comes from the list row". Defect: following a cached session for an agent
// row puts it back as the newest entry, so the next chat closed evicts one the user opened.
test('following a cached session keeps its place in the closed-session cache', async () => {
  const { scheduler } = await connected();
  const ids = ['session-rich', 'session-2', 'session-3', 'session-4', 'session-5'];
  for (const id of ids) {
    const release = acquireSession(demo, id);
    await flush(scheduler);
    release();
  }
  const follow = followSession(demo, 'session-rich');
  await flush(scheduler);
  follow();
  expect(session(demo, 'session-rich')?.session.id).toBe('session-rich');
  const next = acquireSession(demo, 'session-6');
  await flush(scheduler);
  next();
  expect(sessionState(demo, 'session-rich')).toEqual({ kind: 'loading' });
  for (const id of [...ids.slice(1), 'session-6']) expect(session(demo, id)?.session.id).toBe(id);
});

// Perf test 21 at the turn and segment level. Defect: a gap recovery's full snapshot replaces every
// block, so every turn and segment repaints.
test('a resync snapshot identical to the known state keeps the session, its turns and its segments', async () => {
  const { scheduler, source } = await connected();
  const release = acquireSession(demo, 'session-rich');
  await flush(scheduler);
  const known = session(demo, 'session-rich')!;
  const turns = groupTurns(known.session.blocks!, known.session);
  const prose = (turn: Turn) => turn.kind === 'agent' ? turn.parts.find(part => part.kind === 'markdown')?.text ?? '' : '';
  const agent = turns.find(turn => prose(turn))!;
  const segments = splitReply(prose(agent), false);
  source.simulateReconnect();
  await flush(scheduler);
  const after = session(demo, 'session-rich')!;
  expect(after).toBe(known);
  expect(groupTurns(after.session.blocks!, after.session, turns)).toBe(turns);
  // A changed snapshot still shares every block that did not change.
  await source.call('sessions.update', { projectId: known.projectId, sessionId: 'session-rich', title: 'New title' });
  source.simulateReconnect();
  await flush(scheduler);
  const renamed = session(demo, 'session-rich')!;
  expect(renamed).not.toBe(known);
  expect(renamed.session.blocks).toBe(known.session.blocks);
  const regrouped = groupTurns(renamed.session.blocks!, renamed.session, turns);
  const same = regrouped.find(turn => turn.id === agent.id)!;
  expect(same).toBe(agent);
  expect(splitReply(prose(same), false, segments)).toBe(segments);
  release();
});

// Root E36: two machines with identical session ids. Defect: a store keyed by session id alone
// shows one machine's transcript for the other, or a session subscribes without its machine.
test('two machines with the same session id keep separate sessions and subscriptions', async () => {
  const { scheduler, open, subscribes } = await connected();
  const local = acquireSession(demo, 'session-rich');
  const other = acquireSession(remote, 'session-rich');
  expect(open('session')).toBe(2);
  expect(subscribes.filter(entry => entry.topic === 'session').map(entry => entry.options?.env)).toEqual([demo, remote]);
  await flush(scheduler);
  expect(session(demo, 'session-rich')!.session.cwd).not.toBe(session(remote, 'session-rich')!.session.cwd);
  local(); other();
  disposeSessionStore('another-machine');
  expect(session(remote, 'session-rich')).toBeDefined();
});

// D46, root D18, review F4#1: a disconnected machine's sessions are forgotten; one still held on
// screen starts over with a fresh subscription. Defect: a reconnected machine shows the cached
// transcript from before, an unheld subscription stays open, or a held chat never reopens.
test("disposing a machine closes its sessions and clears its closed-session cache", async () => {
  const { scheduler, open } = await connected();
  const closedOne = acquireSession(demo, 'session-2');
  await flush(scheduler);
  closedOne();
  const release = acquireSession(demo, 'session-rich');
  await flush(scheduler);
  disposeSessionStore(demo);
  expect(open('session')).toBe(1);
  expect(sessionState(demo, 'session-2')).toEqual({ kind: 'loading' });
  expect(sessionState(demo, 'session-rich')).toEqual({ kind: 'loading' });
  release();
  expect(open('session')).toBe(0);
  expect(sessionState(demo, 'session-rich')).toEqual({ kind: 'loading' });
});

// PC-7: the chat header selects primitives. Defect: a selector consumer re-renders on every
// transcript delta.
test('a selector consumer re-renders only when its selection changes, at most once per frame', async () => {
  const { scheduler, source } = await connected();
  const release = acquireSession(demo, 'session-2');
  await flush(scheduler);
  let renders = 0;
  const header = (state: Parameters<Parameters<typeof useSessionSelector>[2]>[0]) => ({ title: retained(state)?.session.title, harness: retained(state)?.session.harness });
  const { result } = await renderHook(() => { renders++; return useSessionSelector(demo, 'session-2', header, (a, b) => a.title === b.title && a.harness === b.harness); });
  expect(result.current.title).toBe(session(demo, 'session-2')!.session.title);
  const first = renders;
  const projectId = session(demo, 'session-2')!.projectId;
  await act(async () => {
    await source.call('sessions.send', { sessionId: 'session-2', text: 'More please' });
    await flush(scheduler, 120);
    jest.advanceTimersByTime(16);
  });
  expect(session(demo, 'session-2')!.session.blocks!.length).toBeGreaterThan(2);
  expect(renders).toBe(first);
  await act(async () => {
    await source.call('sessions.update', { projectId, sessionId: 'session-2', title: 'Retitled' });
    await flush(scheduler);
    jest.advanceTimersByTime(16);
  });
  expect(result.current.title).toBe('Retitled');
  expect(renders).toBe(first + 1);
  release();
});

// D108: an agent row reads its session at most four times a second. Defects: the row still hears
// every frame, holds back the first change, or drops the last one of a burst.
test('a throttled selector hears the first change at once, then one per wait, and the last always lands', async () => {
  const { scheduler, source } = await connected();
  const release = acquireSession(demo, 'session-2');
  await flush(scheduler);
  const projectId = session(demo, 'session-2')!.projectId;
  let renders = 0;
  const { result } = await renderHook(() => { renders++; return useSessionSelector(demo, 'session-2', state => retained(state)?.session.title, Object.is, 250); });
  const first = renders;
  const retitle = (title: string) => act(async () => {
    await source.call('sessions.update', { projectId, sessionId: 'session-2', title });
    await flush(scheduler);
    jest.advanceTimersByTime(16);
  });
  await retitle('One');
  expect(result.current).toBe('One');
  expect(renders).toBe(first + 1);
  await retitle('Two');
  await retitle('Three');
  expect(result.current).toBe('One');
  expect(renders).toBe(first + 1);
  await act(async () => { jest.advanceTimersByTime(250); });
  expect(result.current).toBe('Three');
  expect(renders).toBe(first + 2);
  // A quiet wait passes without a read; the next change after it lands at once again.
  await act(async () => { jest.advanceTimersByTime(250); });
  expect(renders).toBe(first + 2);
  await retitle('Four');
  expect(result.current).toBe('Four');
  release();
});

test('a changed selector reads its new field even when the session did not change', async () => {
  const { scheduler } = await connected();
  const release = acquireSession(demo, 'session-rich');
  await flush(scheduler);
  const known = session(demo, 'session-rich')!;
  const hook = await renderHook(({ field }: { field: 'title' | 'model' }) =>
    useSessionSelector(demo, 'session-rich', state => retained(state)?.session[field]),
  { initialProps: { field: 'title' } });
  expect(hook.result.current).toBe(known.session.title);
  await hook.rerender({ field: 'model' });
  expect(hook.result.current).toBe(known.session.model);
  release();
});

// Home's background load of its top rows. Defects: a prefetch that keeps its subscription open, one
// that never reaches the closed cache, or one that downloads a session already held again.
test('a prefetch loads a session into the closed cache, lets its subscription go, and skips a session already held', async () => {
  const { scheduler, open, subscribes } = await connected();
  prefetchSession(demo, 'session-3');
  expect(open('session')).toBe(1);
  await flush(scheduler);
  await act(async () => { jest.advanceTimersByTime(16); });
  expect(open('session')).toBe(0);
  expect(sessionState(demo, 'session-3').kind).toBe('ready');
  const count = subscribes.length;
  prefetchSession(demo, 'session-3');
  expect(subscribes.length).toBe(count);
  const release = acquireSession(demo, 'session-3');
  expect(subscribes.at(-1)?.options?.cursor).toBeDefined();
  release();
});

// A finger on a Home row. Defects: a touch that never opens the chat still filling the closed
// cache (evicting chats the user opened), or a touch that opens it losing the cached session.
test('a warm hold that never opens drops its load; one followed by an open caches it as usual', async () => {
  const { scheduler, open } = await connected();
  const scrolled = warmSession(demo, 'session-3');
  expect(open('session')).toBe(1);
  await flush(scheduler);
  scrolled();
  expect(open('session')).toBe(0);
  expect(sessionState(demo, 'session-3').kind).toBe('loading');
  const touched = warmSession(demo, 'session-3');
  const chat = acquireSession(demo, 'session-3');
  touched();
  await flush(scheduler);
  chat();
  expect(sessionState(demo, 'session-3').kind).toBe('ready');
});

// A topic that ends `environment_offline` (its machine has no connection) reopens from its last
// cursor once the machine is open, and `machineSubscribe` hands that cursor to the store as the
// resume cursor. Defect: without it the store waits for a snapshot, drops the `unchanged` or delta
// reply, and the chat stays on "Conversation unavailable" until Retry.
test('a session topic that ended environment_offline takes the reply to its reopen from the last cursor', async () => {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  await flush(scheduler);
  let end: (() => void) | undefined;
  const reopens: (string | undefined)[] = [];
  const host: HostDataSource = Object.assign(Object.create(source) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => {
      if (topic === 'session' && end) {
        // As the daemon does, a resume from the cursor of the current revision answers `unchanged`.
        reopens.push(options?.cursor);
        const revision = session(demo, 'session-rich')!.revision;
        void Promise.resolve().then(() => (handlers as SubscriptionHandlers<'session'>).snapshot({ kind: 'unchanged', revision }, options!.cursor!));
        return { close() {}, restart() {}, input() {} };
      }
      const subscription = source.subscribe(topic, params, handlers, options);
      if (topic === 'session') end = () => { subscription.close(); handlers.end?.('environment_offline'); };
      return subscription;
    }) as HostDataSource['subscribe'],
  });
  serveMachines({ [demo]: host });
  const release = acquireSession(demo, 'session-rich');
  await flush(scheduler);
  const loaded = session(demo, 'session-rich');
  expect(sessionState(demo, 'session-rich').kind).toBe('ready');
  end!();
  await flush(scheduler);
  expect(reopens).toEqual([expect.any(String)]);
  expect(sessionState(demo, 'session-rich')).toEqual({ kind: 'ready', data: loaded });
  release();
});

// Review L2. Defects: a copy saved during a turn shows that turn working, with its runner, when opened
// offline hours later; or the idle look leaks into live data, so the live sync applies to a copy
// that no longer matches what the daemon sent.
test('a saved copy taken during a turn shows idle, and the live sync applies to the copy as saved', async () => {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  await flush(scheduler);
  let live: HostSession | undefined;
  source.subscribe('session', { sessionId: 'session-rich' }, { snapshot: sync => { if (sync.kind === 'snapshot') live = sync.value; }, event() {} });
  await flush(scheduler);
  const working = [
    { id: 'go', role: 'user', text: 'Keep going', turn: { runId: 'run-live', state: 'running' } },
    { id: 'going', role: 'assistant', text: 'Working on it', streaming: true },
  ] as Block[];
  const running: HostSession = { ...live!, status: 'running', session: { ...live!.session, busy: true, blocks: [...live!.session.blocks!, ...working] } };
  saveTranscript(demo, { session: running, cursor: 'cursor-saved' }, 1);
  const cursors: (string | undefined)[] = [];
  let reply: (() => void) | undefined;
  serveMachines({ [demo]: Object.assign(Object.create(source) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => {
      if (topic !== 'session') return source.subscribe(topic, params, handlers, options);
      cursors.push(options?.cursor);
      reply = () => (handlers as SubscriptionHandlers<'session'>).snapshot({ kind: 'unchanged', revision: running.revision }, options!.cursor!);
      return { close() {}, restart() {}, input() {} };
    }) as HostDataSource['subscribe'],
  }) });
  const release = acquireSession(demo, 'session-rich');
  const shown = session(demo, 'session-rich')!;
  expect(shown).toMatchObject({ status: 'idle', session: { busy: false } });
  expect(shown.session.blocks!.slice(-2)).toMatchObject([{ turn: { runId: 'run-live', state: 'unknown' } }, { streaming: false }]);
  expect(cursors).toEqual(['cursor-saved']);
  reply!();
  expect(sessionState(demo, 'session-rich')).toEqual({ kind: 'ready', data: running });
  release();
});

test('acquire, warm, prefetch and loadOlder forward window sizes, priorities and history calls to the client', async () => {
  const { scheduler } = await connected();
  expect(INITIAL_SESSION_WINDOW_TURNS).toBe(20);
  expect(PREFETCH_SESSION_WINDOW_TURNS).toBe(10);
  const acquireSpy = jest.spyOn(nativeClient.sessions, 'acquire');
  const loadOlderSpy = jest.spyOn(nativeClient.sessions, 'loadOlder').mockResolvedValue(undefined);
  try {
    const open = acquireSession(demo, 'session-rich');
    expect(acquireSpy).toHaveBeenLastCalledWith(
      { environmentId: demo, sessionId: 'session-rich' },
      { view: 'chat', retention: 'opened', window: { turns: INITIAL_SESSION_WINDOW_TURNS }, priority: 0 },
    );
    const warm = warmSession(demo, 'session-2');
    expect(acquireSpy).toHaveBeenLastCalledWith(
      { environmentId: demo, sessionId: 'session-2' },
      { view: 'chat', retention: 'transient', window: { turns: INITIAL_SESSION_WINDOW_TURNS }, priority: 1 },
    );
    const prefetch = prefetchSession(demo, 'session-3');
    expect(acquireSpy).toHaveBeenLastCalledWith(
      { environmentId: demo, sessionId: 'session-3' },
      { view: 'chat', retention: 'opened', window: { turns: PREFETCH_SESSION_WINDOW_TURNS }, priority: 3 },
    );
    await loadOlderSession(demo, 'session-rich', 25);
    expect(loadOlderSpy).toHaveBeenCalledWith({ environmentId: demo, sessionId: 'session-rich' }, 'chat', 25);
    await flush(scheduler);
    open(); warm(); prefetch();
  } finally {
    acquireSpy.mockRestore();
    loadOlderSpy.mockRestore();
  }
});
