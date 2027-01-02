import type { HostDataSource, SubscriptionHandlers, TopicParams } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { HostProject, HostSessionSummary } from '@minicode/protocol';
import { DEMO } from '../testing/chat';
import { serveMachines } from '../testing/machines';
import { disposeSessionStore } from './sessionStore';
import { disposeSessionIndexes, getSessionIndex, type HomeItem } from './sessionIndex';

const rows = (items: readonly HomeItem[]) => items.flatMap(item => item.kind === 'row' ? [item] : []);
const ids = (items: readonly HomeItem[]) => rows(items).map(item => item.session.id);
function frame() { jest.advanceTimersByTime(16); }

beforeEach(() => { jest.useFakeTimers(); });
afterEach(() => { disposeSessionIndexes(); disposeSessionStore(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

function setupLists() {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'empty', scheduler });
  scheduler.advance(0);
  let projects!: SubscriptionHandlers<'projects'>;
  const lists = new Map<string, SubscriptionHandlers<'sessions.list'>>();
  const served: HostDataSource = Object.assign(Object.create(source) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => {
      if (topic === 'projects') projects = handlers as SubscriptionHandlers<'projects'>;
      else if (topic === 'sessions.list') {
        lists.set((params as TopicParams<'sessions.list'>).projectId, handlers as SubscriptionHandlers<'sessions.list'>);
        return { close() {}, restart() {}, input() {} };
      } else return source.subscribe(topic, params, handlers, options);
      return { close() {}, restart() {}, input() {} };
    }) as HostDataSource['subscribe'],
  });
  serveMachines({ [DEMO]: served });
  const index = getSessionIndex(DEMO);
  const projectRows: HostProject[] = ['a', 'b'].map(id => ({ id, name: id, cwd: `/${id}` }));
  const summary = (id: string): HostSessionSummary => ({
    id, projectId: id, title: id, cwd: `/${id}`, harness: 'claude', model: 'claude:opus-5-5',
    runtimeMode: 'supervised', status: 'idle', revision: 1, createdAt: 1, updatedAt: 1,
    latestTurn: { runId: id, state: 'settled' },
  });
  projects.snapshot(projectRows, 'projects');
  for (const project of projectRows) lists.get(project.id)!.snapshot([summary(project.id)], `cursor-${project.id}`);
  frame();
  return { index, lists, summary };
}

test('Home handles 1000 accumulated children under one parent across mixed activity and settlement', () => {
  const { index, lists, summary } = setupLists();
  const child = (id: string, createdAt: number, extra: Partial<HostSessionSummary> = {}): HostSessionSummary => ({
    ...summary('a'), id, title: id, parentSessionId: 'a', createdAt, ...extra,
  });
  const mixed = Array.from({ length: 1000 }, (_, i) =>
    child(
      `c-${i}`,
      i + 2,
      i === 0
        ? { status: 'running', latestTurn: { runId: 'r0', state: 'running' } }
        : i < 8
          ? { backgroundTasks: 1 }
          : i === 8
            ? { sending: true }
            : i === 9
              ? { status: 'running', needsInput: true, attention: { kind: 'question', title: 'Approve?' } }
              : {},
    ),
  );
  lists.get('a')!.snapshot([summary('a'), ...mixed], 'a-1k');
  frame();
  const home = index.selectHomeItems('projects', new Set(), '');
  expect(ids(home)).toEqual(['a', 'b']);
  expect(rows(home).find(row => row.session.id === 'a')).toMatchObject({
    status: 'needs',
    agentsRunning: 9,
    waiting: 'c-9 · Approve?',
  });

  lists.get('a')!.event({
    kind: 'upsert',
    session: child('c-9', 11, { revision: 2, status: 'idle', needsInput: false, attention: undefined }),
  }, 'a-1k-2');
  frame();
  const activeOnly = index.selectHomeItems('projects', new Set(), '');
  expect(rows(activeOnly).find(row => row.session.id === 'a')).toMatchObject({
    status: 'working',
    agentsRunning: 9,
  });

  const allIdle = mixed.map(item => ({ ...item, revision: 3, status: 'idle' as const, needsInput: false, sending: false, backgroundTasks: 0, attention: undefined }));
  lists.get('a')!.snapshot([summary('a'), ...allIdle], 'a-1k-idle');
  frame();
  const idleHome = index.selectHomeItems('projects', new Set(), '');
  expect(rows(idleHome).find(row => row.session.id === 'a')?.agentsRunning).toBeUndefined();
});

test('reading Home with many parents looks at each session a fixed number of times', () => {
  const { index, lists, summary } = setupLists();
  let reads = 0;
  const parents = 60, sessions = 600;
  const list = Array.from({ length: sessions }, (_, at): HostSessionSummary => {
    const parentSessionId = at < parents ? undefined : `a${at % parents}`;
    return Object.defineProperty({ ...summary('a'), id: `a${at}` }, 'parentSessionId', { enumerable: true, get() { reads++; return parentSessionId; } });
  });
  lists.get('a')!.snapshot(list, 'many');
  frame();
  reads = 0;
  expect(index.getRowItems(false)).toHaveLength(parents + 1);
  expect(reads).toBeLessThanOrEqual(sessions * 6);
});
