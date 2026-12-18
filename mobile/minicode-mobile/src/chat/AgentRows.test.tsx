import { Profiler } from 'react';
import { act, render, screen, within } from '@testing-library/react-native';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { disposeMachineData } from '../data/sourceData';
import { ChatHarness, DEMO } from '../testing/chat';
import { counted, settle } from '../testing/home';
import { serveDemo } from '../testing/machines';
import type { HostDataSource, SubscriptionHandlers } from '@minicode/host';
import type { Block, HostSession, HostSessionSummary, WatchedSession } from '@minicode/protocol';
import { useWatching } from '../data/agents';
import type { SessionState } from '../data/sessionStore';
import { turnsOfSession } from './turns';
import { AgentPlacementContext, AgentRow, AgentRows, liveStatusReader, settledStatus, turnWindows, type AgentPlacement } from './AgentRows';

/** The `agents` scenario's clock: the parent's turns start at T+1000, T+20000 and T+30000. */
const T = 1791460500000;

async function show(turnStarts: number[], turns: number) {
  const scheduler = createManualScheduler();
  const world = counted(createMockHost({ scenario: 'agents', scheduler }));
  serveDemo(world.host);
  const placement: AgentPlacement = { machineKey: DEMO, parentId: 'agent-parent', turnStarts, turnIndex: new Map(), open: () => {}, runs: new Map(), openRun: () => {} };
  await render(<ChatHarness sessionId="agent-parent" projectId="project-atlas"><AgentPlacementContext.Provider value={placement}>
    {Array.from({ length: turns }, (_, index) => <AgentRows key={index} parentId="agent-parent" turnIndex={index} turnStarts={turnStarts} />)}
  </AgentPlacementContext.Provider></ChatHarness>);
  await settle(scheduler);
  return world;
}
const rowsOf = (index: number) => screen.queryByTestId(`agents:${index}`) ? within(screen.getByTestId(`agents:${index}`)).getAllByRole('button').map(row => row.props.accessibilityLabel as string) : [];

beforeEach(() => { jest.useFakeTimers(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

// D237 placement: a turn holds [its start, the next turn's start). Defect: a child created exactly
// as a turn starts lands under the turn before it, or children before the first turn are lost.
test('a child created at a turn boundary sits under the turn that starts there', async () => {
  await show([T + 2500, T + 3000, T + 30000], 3);
  // Token fixer (T+2000) predates the first turn and sits under it; Docs updater starts with turn 1.
  expect(rowsOf(0)).toEqual(['Token fixer, Done']);
  expect(rowsOf(1)).toEqual(['Docs updater, Waiting for approval…']);
  expect(rowsOf(2)).toEqual([expect.stringMatching(/^Test writer, /)]);
  const first = within(screen.getByTestId('agents:0'));
  expect(first.getByTestId('signature-pill')).toBeOnTheScreen();
  expect(first.getByText('Done')).toBeOnTheScreen();
  for (const id of ['unseen-dot', 'needs-dot', 'failed-dot', 'working-dot']) expect(screen.queryByTestId(id)).toBeNull();
  expect(first.queryByText('·')).toBeNull();
  expect(first.queryByText('Opus 5.5')).toBeNull();
});

// D237 row status. Defect: a settled or waiting child opens its whole session for a row.
test('only a running child follows its session; settled and waiting children read their list row', async () => {
  const world = await show([T + 1000, T + 20000, T + 30000], 3);
  const sessions = world.subscribes.flatMap(entry => entry.topic === 'session' ? [(entry.params as { sessionId: string }).sessionId] : []);
  expect(sessions).toEqual(['agent-parent', 'agent-test-writer']);
  await act(async () => { jest.advanceTimersByTime(250); });
  expect(rowsOf(2)).toEqual(['Test writer, Exploring project…']);
});

// Owner, 2026-10-24: a failed agent's status already reads red, so its pill stays neutral.
// Defect: the pill's name turns red as well.
test("a failed child's pill stays neutral and only its status reads red", async () => {
  const scheduler = createManualScheduler();
  serveDemo(createMockHost({ scenario: 'agents', scheduler }));
  const failed: HostSessionSummary = {
    id: 'agent-token-fixer', projectId: 'project-atlas', cwd: '/w', title: 'Failed child', harness: 'pi', model: 'pi:default', runtimeMode: 'supervised',
    status: 'idle', createdAt: T, updatedAt: T, revision: 1, latestTurn: { runId: 'r', state: 'failed', error: 'boom' },
  };
  await render(<ChatHarness sessionId="agent-token-fixer" projectId="project-atlas"><AgentRow machineKey={DEMO} row={failed} onOpen={() => {}} /></ChatHarness>);
  await settle(scheduler);
  const colorOf = (text: string) => [screen.getByText(text).props.style].flat(Infinity).reduce((color, style) => style?.color ?? color, undefined);
  expect(colorOf('Failed')).toBeDefined();
  expect(colorOf('Failed child')).not.toBe(colorOf('Failed'));
});

const ready = (blocks: Block[]): SessionState => ({ kind: 'ready', data: {
  projectId: 'project-atlas',
  session: { id: 'agent', cwd: '/w', harness: 'claude', model: 'claude:opus-5-5', modelSettings: {}, runtimeMode: 'supervised', title: 'Agent', busy: true, blocks },
} as HostSession });
const read = (id: string): Block => ({ id, role: 'tool', title: 'Read', kind: 'read' });

test("a running row reader keeps the followed snapshot's settled work summary", () => {
  const liveStatusOf = liveStatusReader();
  const state = ready([
    { id: 'u', role: 'user', text: 'Read the file', turn: { runId: 'previous', state: 'settled' } },
    { ...read('t'), status: 'completed' },
  ]);
  if (state.kind !== 'ready') throw new Error('Expected synthetic ready state');
  state.data.session.busy = false;
  expect(liveStatusOf(state)).toMatchObject({ label: 'Read t', live: false, wave: false });
});

// D108. Defect: a row keyed by block rolls, and remounts its wave, on every call of an agent
// reading file after file, though its words never change.
test("a running agent's row status changes only when its words do", () => {
  const liveStatusOf = liveStatusReader();
  const ask: Block = { id: 'u', role: 'user', text: 'Go', turn: { runId: 'r', state: 'running' } };
  const first = liveStatusOf(ready([ask, read('t1')]));
  expect(first).toMatchObject({ label: 'Reading file…', live: true, wave: true });
  expect(liveStatusOf(ready([ask, read('t1'), read('t2')]))).toEqual(first);
  const edit = liveStatusOf(ready([ask, read('t1'), read('t2'), { id: 't3', role: 'tool', title: 'Edit', kind: 'edit' }]));
  expect(edit.label).toBe('Editing file…');
  expect(edit.key).not.toBe(first.key);
});

// Review F4#2. Defect: each read of a running agent's session rebuilds every turn of its
// transcript, though only the last one changed.
test("a running agent's row reuses the turns a delta left alone", () => {
  const liveStatusOf = liveStatusReader();
  const earlier: Block[] = [{ id: 'u0', role: 'user', text: 'First', turn: { runId: 'r0', state: 'settled' } }, { id: 'a0', role: 'assistant', text: 'Done' }];
  const ask: Block = { id: 'u1', role: 'user', text: 'Go', turn: { runId: 'r1', state: 'running' } };
  const before = ready([...earlier, ask, read('t1')]);
  const after = ready([...earlier, ask, read('t1'), read('t2')]);
  liveStatusOf(before);
  liveStatusOf(after);
  const [kept] = turnsOfSession((after as { data: HostSession }).data.session);
  expect(kept).toBe(turnsOfSession((before as { data: HostSession }).data.session)[0]);
});

test('row status words come from the list row', () => {
  expect(settledStatus({ needsInput: true, attention: { kind: 'question', title: 'Fixture format' } }).label).toBe('Asking a question…');
  expect(settledStatus({ needsInput: true, attention: { kind: 'approval', title: 'Update README.md' } }).label).toBe('Waiting for approval…');
  expect(settledStatus({ latestTurn: { runId: 'r', state: 'settled' } }).label).toBe('Done');
  expect(settledStatus({ latestTurn: { runId: 'r', state: 'failed', error: 'boom' } }).label).toBe('Failed');
  expect(settledStatus({ latestTurn: { runId: 'r', state: 'interrupted' } }).label).toBe('Stopped');
  // Owner report 2026-10-23. Defect: an agent whose turn ended over the reviewer it backgrounded reads "Done".
  expect(settledStatus({ latestTurn: { runId: 'r', state: 'settled' }, backgroundTasks: 1, backgroundAgents: 1 })).toEqual({ key: 'background-agents', label: 'Background agent…', live: true, wave: true });
});

// Owner report 2026-10-23: the agents sheet and the parent's rows read "Done" while the agent's
// background work ran. Defects: such a row says Done, or never names the work its session lists.
test("a child's background work names itself on its row, with the titles its session lists", async () => {
  const scheduler = createManualScheduler();
  const world = counted(createMockHost({ scenario: 'agents', scheduler }));
  serveDemo(world.host);
  const row = (id: string, fields: Partial<HostSessionSummary>): HostSessionSummary => ({ id, projectId: 'project-atlas', title: id, harness: 'claude', model: 'claude:opus-5-5',
    runtimeMode: 'supervised', status: 'idle', needsInput: false, createdAt: T, updatedAt: T, revision: 1, cwd: '/w', latestTurn: { runId: id, state: 'settled' }, ...fields });
  await render(<ChatHarness sessionId="agent-parent" projectId="project-atlas">
    <AgentRow machineKey={DEMO} row={row('agent-wake', { backgroundTasks: 1 })} onOpen={() => {}} />
    <AgentRow machineKey={DEMO} row={row('reviewer-waits', { backgroundTasks: 1, backgroundAgents: 1 })} onOpen={() => {}} />
  </ChatHarness>);
  await settle(scheduler);
  jest.advanceTimersByTime(2000);
  await settle(scheduler);
  const labels = screen.getAllByRole('button').map(button => button.props.accessibilityLabel as string);
  expect(labels).toEqual([expect.stringContaining('agent-wake, Background command · pnpm dev…'), expect.stringContaining('reviewer-waits, Background agent…')]);
  // Owner ruling 2026-10-23: only commands left is background, its own subagent still running is working.
  expect(screen.queryByTestId('background-dot')).toBeNull();
  expect(screen.queryByTestId('working-dot')).toBeNull();
});

test('turn windows count agent turns with a start time, in order', () => {
  const { turnStarts, turnIndex } = turnWindows([
    { kind: 'agent', id: 'agent:a' }, { kind: 'user', id: 'user:b', startedAt: 5 }, { kind: 'agent', id: 'agent:b', startedAt: 5 },
    { kind: 'agent', id: 'agent:steer', startedAt: 5, continuation: true }, { kind: 'agent', id: 'agent:c', startedAt: 9 },
  ]);
  expect(turnStarts).toEqual([5, 9]);
  expect([...turnIndex]).toEqual([['agent:b', 0], ['agent:c', 1]]);
});

test('a child waiting on a question leads with the question orb and one waiting on approval with the attention orb, as the feed does', async () => {
  const scheduler = createManualScheduler();
  serveDemo(createMockHost({ scenario: 'agents', scheduler }));
  const waiting = (id: string, kind: 'question' | 'approval'): HostSessionSummary => ({ id, projectId: 'project-atlas', title: id, harness: 'claude', model: 'claude:opus-5-5',
    runtimeMode: 'supervised', status: 'idle', needsInput: true, attention: { kind, title: 'Synthetic' }, createdAt: T, updatedAt: T, revision: 1, cwd: '/w' });
  await render(<ChatHarness sessionId="agent-parent" projectId="project-atlas">
    <AgentRow machineKey={DEMO} row={waiting('asks', 'question')} onOpen={() => {}} />
    <AgentRow machineKey={DEMO} row={waiting('approves', 'approval')} onOpen={() => {}} />
  </ChatHarness>);
  await settle(scheduler);
  expect(screen.getAllByTestId('agent-orb-question', { includeHiddenElements: true })).toHaveLength(1);
  expect(screen.getAllByTestId('agent-orb-attention', { includeHiddenElements: true })).toHaveLength(1);
});

test('useWatching deduplicates identical snapshots while preserving row, reports and tombstone updates', async () => {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'agents', scheduler });
  const watchingHandlers = new Set<SubscriptionHandlers<'agents.watching'>>();
  const host: HostDataSource = Object.assign(Object.create(source) as HostDataSource, {
    subscribe: ((topic, params, handler, options) => {
      if (topic === 'agents.watching') {
        const typed = handler as SubscriptionHandlers<'agents.watching'>;
        watchingHandlers.add(typed);
        return { close() { watchingHandlers.delete(typed); }, restart() {}, input() {} };
      }
      return source.subscribe(topic, params, handler, options);
    }) as HostDataSource['subscribe'],
  });
  serveDemo(host);

  const observed: (readonly WatchedSession[] | undefined)[] = [];
  let commits = 0;
  function Probe() {
    observed.push(useWatching(DEMO, 'agent-parent', true));
    return null;
  }
  await render(<Profiler id="watch" onRender={() => { commits++; }}><Probe /></Profiler>);
  const emit = (sessions: WatchedSession[]) => act(async () => {
    for (const handler of watchingHandlers) handler.event({ sessions }, '1');
  });
  const base: WatchedSession = {
    sessionId: 'child-1',
    relation: 'child',
    reports: false,
    row: { projectId: 'project-atlas', title: 'Worker', harness: 'claude', status: 'idle', needsInput: false, createdAt: T },
  };
  await emit([base]);
  const first = observed.at(-1);
  expect(first).toHaveLength(1);

  const commitsBeforeEqual = commits;
  await emit([structuredClone(base)]);
  expect(commits).toBe(commitsBeforeEqual);
  expect(observed.at(-1)).toBe(first);

  await emit([{ ...base, reports: true }]);
  expect(observed.at(-1)?.[0]?.reports).toBe(true);

  await emit([{ ...base, reports: true, row: { ...base.row!, status: 'running' } }]);
  expect(observed.at(-1)?.[0]?.row?.status).toBe('running');

  const tombstone = {
    title: 'Worker',
    createdAt: T,
    deletedAt: T + 1000,
    deletedBy: { kind: 'user' as const },
    affected: 1,
    harness: 'claude',
    mascot: 'fox',
  };
  await emit([{ sessionId: 'child-1', relation: 'child', reports: true, tombstone }]);
  expect(observed.at(-1)?.[0]?.tombstone?.affected).toBe(1);

  await emit([{ sessionId: 'child-1', relation: 'child', reports: true, tombstone: { ...tombstone, affected: 3, mascot: 'owl', harness: 'codex', deletedBy: { kind: 'agent', sessionId: 'lead-1' } } }]);
  const updated = observed.at(-1)?.[0]?.tombstone;
  expect(updated?.affected).toBe(3);
  expect(updated?.mascot).toBe('owl');
  expect(updated?.harness).toBe('codex');
  expect(updated?.deletedBy).toEqual({ kind: 'agent', sessionId: 'lead-1' });
});
