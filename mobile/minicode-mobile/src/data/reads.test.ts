import { configureHost, type HostDataSource, type SubscriptionHandlers, type TopicParams } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { HostSession } from '@minicode/protocol';
import { retained } from '../app/types';
import { act, renderHook } from '@testing-library/react-native';
import { File } from 'expo-file-system';
import { DEMO, openSession } from '../testing/chat';
import { serveMachines } from '../testing/machines';
import { blobFile, disposeBlobCache, useBlobImage } from './blobCache';
import { disposeSessionIndexes, getSessionIndex } from './sessionIndex';
import { disposeSessionStore } from './sessionStore';

// The store notifies on animation frames; fake timers keep them inside each test.
beforeEach(() => { jest.useFakeTimers(); });
afterEach(() => { disposeSessionStore(); disposeBlobCache(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

test('append consumer uses UTF-16 offsets and recovers once after a mismatch', () => {
  const source = createMockHost({ scenario: 'demo', scheduler: createManualScheduler() });
  let handlers!: SubscriptionHandlers<'session'>;
  const restart = jest.fn();
  configureHost({ ...source, subscribe: (_topic, _params, value) => {
    handlers = value as SubscriptionHandlers<'session'>;
    return { close() {}, restart, input() {} };
  } });
  const session = openSession('append');
  const baseline: HostSession = { app: 'minicode', projectId: 'project', revision: 1, createdAt: 0, updatedAt: 0, status: 'running',
    session: { id: 'append', harness: 'claude', model: 'claude:test', modelSettings: {}, runtimeMode: 'supervised', cwd: '/fixture', title: 'Append', busy: true,
      blocks: [{ id: 'reply', role: 'assistant', text: 'é😀' }] } };
  handlers.snapshot({ kind: 'snapshot', value: baseline }, '1');
  const next = { ...baseline, revision: 2 };
  handlers.event({ kind: 'delta', base: 1, value: next, blocks: [], appends: [{ blockId: 'reply', from: 3, append: ' more' }] }, '2');
  expect(session.value()?.session.blocks?.[0]).toMatchObject({ role: 'assistant', text: 'é😀 more' });
  const bad = { kind: 'delta' as const, base: 2, value: { ...baseline, revision: 3 }, blocks: [], appends: [{ blockId: 'reply', from: 2, append: ' wrong' }] };
  handlers.event(bad, 'bad'); handlers.event(bad, 'bad-again');
  expect(restart).toHaveBeenCalledTimes(1);
  expect(session.value()?.session.blocks?.[0]).toMatchObject({ role: 'assistant', text: 'é😀 more' });
  handlers.snapshot({ kind: 'snapshot', value: { ...baseline, revision: 8, session: { ...baseline.session, blocks: [{ id: 'reply', role: 'assistant', text: 'é😀 correct' }] } } }, '8');
  expect(session.state()).toMatchObject({ kind: 'ready', data: { revision: 8, session: { blocks: [{ text: 'é😀 correct' }] } } });
  session.release();
});

test('stress reads all 200 summaries and the full 400-block transcript, and a reconnect resyncs a change made while the connection was down', async () => {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'stress', scheduler });
  const resyncs: string[] = [];
  const watch = (handlers: SubscriptionHandlers<'session'>): SubscriptionHandlers<'session'> => Object.assign(Object.create(handlers) as SubscriptionHandlers<'session'>, {
    snapshot: (...item: Parameters<typeof handlers.snapshot>) => { resyncs.push('snapshot'); handlers.snapshot(...item); },
    unchanged: (...item: Parameters<NonNullable<typeof handlers.unchanged>>) => { resyncs.push('unchanged'); handlers.unchanged?.(...item); },
    event: (...item: Parameters<typeof handlers.event>) => { if (source.status.kind === 'open') handlers.event(...item); },
  });
  const recording: HostDataSource = Object.assign(Object.create(source) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => source.subscribe(topic, params, topic === 'session' ? watch(handlers as SubscriptionHandlers<'session'>) as typeof handlers : handlers, options)) as HostDataSource['subscribe'],
  });
  serveMachines({ [DEMO]: recording });
  const session = openSession('session-rich');
  scheduler.advance(0);
  const projectId = session.value()!.projectId;
  const index = getSessionIndex(DEMO);
  const listed = () => [...index.selectHomeItems('projects', new Set(), '', projectId), ...index.selectArchivedItems('', projectId)].filter(item => item.kind === 'row');
  const until = async (done: () => boolean, what: string) => {
    for (let round = 0; round < 50 && !done(); round++) { scheduler.advance(0); jest.advanceTimersByTime(16); await Promise.resolve(); }
    if (!done()) throw new Error(`${what} did not happen within 50 scheduler rounds`);
  };
  await until(() => listed().length === 200, 'listing all 200 summaries');
  const transcript = Array.from({ length: 400 }, (_, n) => `long-${n}`);
  expect(session.value()?.session.blocks?.map(block => block.id)).toEqual(transcript);
  const before = resyncs.length;
  source.simulateReconnect();
  await source.call('sessions.update', { projectId, sessionId: 'session-rich', title: 'Renamed while reconnecting' });
  await until(() => resyncs.length > before && session.value()?.session.title === 'Renamed while reconnecting', 'the reconnect resubscribing to the renamed session');
  expect(session.value()?.session.blocks?.map(block => block.id)).toEqual(transcript);
  disposeSessionIndexes(); session.release();
  const closed = session.state();
  source.simulateReconnect(); scheduler.advance(0);
  source.simulateReconnect(); scheduler.advance(0);
  expect(session.state()).toBe(closed);
});

test('releasing before queued snapshots suppresses stale data; unavailable IDs report errors, not empty histories', () => {
  const scheduler = createManualScheduler();
  configureHost(createMockHost({ scenario: 'demo', scheduler }));
  const stale = openSession('session-rich');
  stale.release(); scheduler.advance(0);
  expect(stale.state()).toEqual({ kind: 'loading' });
  const missing = openSession('missing');
  scheduler.advance(0);
  expect(missing.state()).toMatchObject({ kind: 'error', message: 'Conversation unavailable: the machine can’t find it' });
  missing.release();
});

test('existing image content comes from real blob bytes into the file cache; missing blobs fail visibly', async () => {
  const source = createMockHost({ scenario: 'demo', scheduler: createManualScheduler() });
  configureHost(source);
  const blobId = '00000000-0000-4000-8000-000000000001';
  const { size } = await source.call('blobs.read', { id: blobId, offset: 0 });
  const image = { blobId, mimeType: 'image/png', name: 'sidebar.png', size };
  const shown = await renderHook(() => useBlobImage(DEMO, image));
  await act(async () => { for (let round = 0; round < 12; round++) await Promise.resolve(); });
  expect(shown.result.current).toMatchObject({ state: 'ready', uri: blobFile(DEMO, blobId).uri });
  expect(new File(shown.result.current.uri!).bytesSync().slice(1, 4)).toEqual(new Uint8Array([0x50, 0x4e, 0x47]));
  const missing = await renderHook(() => useBlobImage(DEMO, { ...image, blobId: 'missing' }));
  await act(async () => { for (let round = 0; round < 12; round++) await Promise.resolve(); });
  expect(missing.result.current).toMatchObject({ state: 'error', error: expect.stringContaining('Unknown blob') });
});

test('a corrupted delta triggers a real restart snapshot; session end retains the last transcript', async () => {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  let corrupted = false;
  const restarts: string[] = [];
  const decorated: HostDataSource = { ...source, subscribe: (topic, params, handlers, options) => {
    if (topic !== 'session') return source.subscribe(topic, params, handlers, options);
    const sessionHandlers = handlers as SubscriptionHandlers<'session'>;
    const subscription = source.subscribe('session', params as TopicParams<'session'>, { ...sessionHandlers, event(sync, cursor) {
      if (!corrupted && sync.kind === 'delta') { corrupted = true; sessionHandlers.event({ ...sync, base: sync.base + 1 }, cursor); }
      else sessionHandlers.event(sync, cursor);
    } }, options);
    return { ...subscription, restart() { restarts.push(topic); subscription.restart(); } };
  } }; configureHost(decorated);
  const session = openSession('session-rich'); scheduler.advance(0);
  await source.call('sessions.send', { sessionId: 'session-rich', text: 'Read the current source' }); scheduler.advance(0);
  expect(restarts).toEqual(['session']);
  const sent = (state: ReturnType<typeof session.state>) => retained(state)?.session.blocks?.some(block => block.role === 'user' && block.text === 'Read the current source');
  expect(sent(session.state())).toBe(true);
  await source.call('sessions.delete', { sessionId: 'session-rich', projectId: 'project-minicode' }); scheduler.advance(0);
  expect(session.state()).toMatchObject({ kind: 'error', message: 'Conversation unavailable: the machine can’t find it' });
  expect(sent(session.state())).toBe(true);
  session.release();
});
