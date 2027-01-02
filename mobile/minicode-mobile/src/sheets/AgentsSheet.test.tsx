import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import { AccessibilityInfo, AppState, StyleSheet } from 'react-native';
import { WORK_HOLD_MS } from '@minicode/core';
import type { HostDataSource, SubscriptionHandlers, TopicParams } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { DEFAULT_APPEARANCE, deriveTheme } from '@minicode/theme';
import type { Block, HostSession, HostSessionSummary } from '@minicode/protocol';
import { disposeMachineData } from '../data/sourceData';
import { ChatHarness, DEMO } from '../testing/chat';
import { settle } from '../testing/home';
import { serveDemo } from '../testing/machines';
import { AgentsSheet } from './AgentsSheet';

/** A Claude Code run the `agents` scenario's parent spawned, which its transcript lacks. */
const RUN: Block = {
  id: 'run-trace', role: 'tool', title: 'Task: Trace ticket refresh paths', kind: 'task', status: 'completed', detail: 'Three paths refresh the ticket.',
  agentRun: { name: 'Trace ticket refresh paths', model: 'claude-haiku-4-5', steps: [] },
};
/** The mock with `RUN` at the end of `agent-parent`'s transcript. */
function withRun(source: ReturnType<typeof createMockHost>): HostDataSource {
  return Object.assign(Object.create(source) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => {
      if (topic !== 'session' || (params as TopicParams<'session'>).sessionId !== 'agent-parent') return source.subscribe(topic, params, handlers, options);
      const session = handlers as SubscriptionHandlers<'session'>;
      return source.subscribe('session', params as TopicParams<'session'>, { ...session, snapshot: (sync, cursor) => session.snapshot(sync.kind === 'snapshot'
        ? { ...sync, value: { ...sync.value, session: { ...sync.value.session, blocks: [...sync.value.session.blocks ?? [], RUN] } } } : sync, cursor) }, options);
    }) as HostDataSource['subscribe'],
  });
}

type SessionChange = { id: string; change: (session: HostSession['session']) => HostSession['session'] };
function withSession(source: HostDataSource, { id, change }: SessionChange): HostDataSource {
  return Object.assign(Object.create(source) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => {
      if (topic !== 'session' || (params as TopicParams<'session'>).sessionId !== id) return source.subscribe(topic, params, handlers, options);
      const session = handlers as SubscriptionHandlers<'session'>;
      return source.subscribe('session', params as TopicParams<'session'>, { ...session, snapshot: (sync, cursor) => session.snapshot(sync.kind === 'snapshot'
        ? { ...sync, value: { ...sync.value, session: change(sync.value.session) } } : sync, cursor) }, options);
    }) as HostDataSource['subscribe'],
  });
}

async function show(sessionId: string, { onOpenSession = () => {}, onOpenRun = () => {}, run = false, session, rows = value => value }: {
  onOpenSession?: (sessionId: string, projectId: string) => void; onOpenRun?: (runId: string) => void; run?: boolean; session?: SessionChange;
  rows?: (value: HostSessionSummary[]) => HostSessionSummary[];
} = {}) {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'agents', scheduler });
  const withRuns = run ? withRun(source) : source;
  const base = session ? withSession(withRuns, session) : withRuns;
  let publish!: (change: (value: HostSessionSummary[]) => HostSessionSummary[]) => void;
  const decorated = Object.assign(Object.create(base) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => {
      if (topic !== 'sessions.list' || (params as TopicParams<'sessions.list'>).projectId !== 'project-atlas') return base.subscribe(topic, params, handlers, options);
      const list = handlers as SubscriptionHandlers<'sessions.list'>;
      return base.subscribe('sessions.list', params as TopicParams<'sessions.list'>, { ...list, snapshot: (value, cursor) => {
        if (!Array.isArray(value)) { list.snapshot(value, cursor); return; }
        let current = rows(value);
        publish = change => { current = change(current).map(row => ({ ...row, revision: row.revision + 1 })); list.snapshot(current, cursor); };
        list.snapshot(current, cursor);
      } }, options);
    }) as HostDataSource['subscribe'],
  });
  serveDemo(decorated);
  await render(<ChatHarness sessionId={sessionId} projectId="project-atlas">
    <AgentsSheet machineKey={DEMO} sessionId={sessionId} onOpenSession={onOpenSession} onOpenRun={onOpenRun} data={undefined} resolve={() => {}} />
  </ChatHarness>);
  await settle(scheduler);
  return { scheduler, publish: (change: (value: HostSessionSummary[]) => HostSessionSummary[]) => publish(change) };
}
const buttons = () => screen.getAllByRole('button').map(item => item.props.accessibilityLabel as string);
const rowOf = (name: string) => screen.getAllByRole('button').find(item => (item.props.accessibilityLabel as string).startsWith(`${name},`))!;
/** The fixture with Token fixer's own agent settled, so Token fixer is a plain finished member. */
const settledBelow = (value: HostSessionSummary[]) => value.map(row => row.id === 'agent-fixture-builder'
  ? { ...row, status: 'idle' as const, needsInput: false, attention: null, latestTurn: { runId: 'fixture', state: 'settled' as const } } : row);
const headings = () => screen.getAllByRole('header').map(item => item.props.children as string);

const currentState = Object.getOwnPropertyDescriptor(AppState, 'currentState')!;
beforeEach(() => {
  jest.useFakeTimers();
  Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true, writable: true });
  jest.spyOn(AccessibilityInfo, 'isReduceMotionEnabled').mockResolvedValue(false);
});
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); jest.restoreAllMocks(); Object.defineProperty(AppState, 'currentState', currentState); });

// R5; owner 2026-10-22: "Working agents are at the top". Defects: the sheet leaves out a parent's
// agents, ranks finished agents above working ones, or opens the wrong session.
test("a parent's agents sheet puts attention, its own or a sub-agent's, then work, then completed reports, each opening its thread", async () => {
  const opened: string[] = [];
  await show('agent-parent', { onOpenSession: id => opened.push(id) });
  expect(headings()).toEqual(['Agents', 'Minicode']);
  expect(buttons()).toEqual(['Token fixer, Sub-agent asking', 'Docs updater, Waiting for approval', expect.stringMatching(/^Test writer, /)]);
  expect(screen.queryByText('Started by')).toBeNull();
  await fireEvent.press(screen.getByRole('button', { name: 'Docs updater, Waiting for approval' }));
  expect(opened).toEqual(['agent-docs-updater']);
});

// Owner rulings 2026-10-22. Defects: a grandchild's question leaves its Done ancestor among the
// finished, a running grandchild stops keeping it working, a grandchild's failure lifts it, or the
// row's words don't say why it sits where it does, or not in the color of its own waiting words.
test("a Done agent rises for its sub-agent's question and says so in the waiting color", async () => {
  await show('agent-parent');
  expect(buttons().map(label => label.split(',')[0])).toEqual(['Token fixer', 'Docs updater', 'Test writer']);
  expect(buttons()[0]).toBe('Token fixer, Sub-agent asking');
  const color = (row: string, text: string) => StyleSheet.flatten(within(rowOf(row)).getByText(text).props.style).color;
  expect(color('Token fixer', 'Sub-agent asking')).toBe(color('Docs updater', 'Waiting for approval'));
});

// Review L1 (2026-10-23). Defect: an agent with only its own background tasks, lifted by a
// sub-agent's question, reads "Done" at the top, since background work has no words of its own.
test('a row whose own work is only background tasks says its sub-agent asks', async () => {
  await show('agent-parent', { rows: value => value.map(row => row.id === 'agent-token-fixer' ? { ...row, backgroundTasks: 1,
    lastUserChange: { at: 1791460540000, changes: [{ kind: 'modelSetting', key: 'effort', to: 'high' }] } } : row) });
  expect(buttons()[0]).toBe('Token fixer, Sub-agent asking');
});

// Owner ruling 2026-10-23 (backend D278). Defects: an agent left with only background commands,
// its own or a sub-agent's, falls below working agents, or reads, or marks itself, as Working or
// Done; one whose own subagent still runs doesn't mark itself working.
const ownRow = (patch: Partial<HostSessionSummary>) => (value: HostSessionSummary[]) => settledBelow(value).map(row => row.id === 'agent-token-fixer' ? { ...row, ...patch } : row);

test('an agent left with only background commands stays with the working agents and says background', async () => {
  await show('agent-parent', { rows: ownRow({ backgroundTasks: 1 }) });
  expect(buttons().map(label => label.split(',')[0])).toEqual(['Docs updater', 'Token fixer', 'Test writer']);
  expect(buttons()[1]).toBe('Token fixer, Background');
  expect(within(rowOf('Token fixer')).getByTestId('background-dot')).toBeOnTheScreen();
});

test("a titled background command leaves the row its agent's title and the word Background, not the command's words", async () => {
  const theme = deriveTheme(DEFAULT_APPEARANCE);
  const world = await show('agent-parent', { session: { id: 'agent-token-fixer', change: value => ({ ...value, backgroundTasks: ['Watch PR 2159 checks in background, 6000s bound, fail-fast'] }) }, rows: value => ownRow({ backgroundTasks: 1 })(value)
    .map(row => row.id === 'agent-token-fixer' ? { ...row, title: 'Monitor PR 2159 checks' } : row) });
  await settle(world.scheduler, WORK_HOLD_MS);
  await act(async () => { jest.advanceTimersByTime(WORK_HOLD_MS); });
  const row = rowOf('Monitor PR 2159 checks');
  expect(row.props.accessibilityLabel).toBe('Monitor PR 2159 checks, Background');
  expect(within(row).getByText('Monitor PR 2159 checks')).toHaveProp('numberOfLines', 1);
  expect(within(row).getByTestId('background-dot')).toBeOnTheScreen();
  expect(within(row).getByText('Background')).toHaveStyle({ color: theme.working, fontSize: StyleSheet.flatten(within(rowOf('Docs updater')).getByText('Waiting for approval').props.style).fontSize });
  expect(screen.queryByText(/Watch PR 2159|Background command/)).toBeNull();
});

test('an agent whose own subagent still runs works', async () => {
  await show('agent-parent', { rows: ownRow({ backgroundTasks: 1, backgroundAgents: 1 }) });
  expect(buttons()[1]).toBe('Token fixer, Background agent');
  expect(within(rowOf('Token fixer')).getByTestId('working-dot')).toBeOnTheScreen();
});

test("an agent whose sub-agent is left with only background commands says so and stays with the working agents", async () => {
  await show('agent-parent', { rows: value => settledBelow(value).map(row => row.id === 'agent-fixture-builder' ? { ...row, backgroundTasks: 1 } : row) });
  expect(buttons().map(label => label.split(',')[0])).toEqual(['Docs updater', 'Token fixer', 'Test writer']);
  expect(buttons()[1]).toBe('Token fixer, Sub-agent in background');
  expect(within(rowOf('Token fixer')).getByTestId('background-dot')).toBeOnTheScreen();
});

test('a Done agent stays working while its sub-agent runs and says so', async () => {
  await show('agent-parent', { rows: value => value.map(row => row.id === 'agent-fixture-builder' ? { ...row, needsInput: false, attention: null } : row) });
  expect(buttons().map(label => label.split(',')[0])).toEqual(['Docs updater', 'Token fixer', 'Test writer']);
  expect(buttons()[1]).toBe('Token fixer, Sub-agent working');
});

// Plan 2026-10-30-auto-archive, iPhone parity. Defect: an archived child stays on the sheet, which the desktop drops, even with work below it.
test('an archived child leaves the sheet', async () => {
  await show('agent-parent', { rows: value => value.map(row => row.id === 'agent-token-fixer' ? { ...row, archived: true, archivedAt: 1791460540000 } : row) });
  expect(buttons().map(label => label.split(',')[0])).toEqual(['Docs updater', 'Test writer']);
});

test('a parent with no living session children still lists static tombstones in its agents sheet', async () => {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'agents', scheduler });
  serveDemo(source);
  for (const kind of ['user', 'stop', 'settings', 'archive']) await source.call('sessions.delete', { projectId: 'project-notes', sessionId: `agent-intervention-${kind}` });
  const opened = jest.fn();
  await render(<ChatHarness sessionId="agent-intervention-parent" projectId="project-notes">
    <AgentsSheet machineKey={DEMO} sessionId="agent-intervention-parent" onOpenSession={opened} onOpenRun={() => {}} data={undefined} resolve={() => {}} />
  </ChatHarness>);
  await settle(scheduler);
  expect(screen.getAllByText('Deleted by you')).toHaveLength(5);
  expect(screen.queryByRole('button', { name: /Deleted by you/ })).toBeNull();
  expect(opened).not.toHaveBeenCalled();
});

test('a Done agent whose sub-agent failed stays below working agents', async () => {
  await show('agent-parent', { rows: value => value.map(row => row.id === 'agent-fixture-builder' ? { ...row, status: 'idle', needsInput: false, attention: null, latestTurn: { runId: 'fail', state: 'failed' } } : row) });
  expect(buttons().map(label => label.split(',')[0])).toEqual(['Docs updater', 'Test writer', 'Token fixer']);
  expect(buttons()[2]).toBe('Token fixer, Done');
});

test('positions coalesce while statuses stay live, touching freezes movement, and finished reports never become attention', async () => {
  const world = await show('agent-parent', { rows: value => settledBelow(value).map(row => row.id === 'agent-docs-updater' ? { ...row, status: 'idle', needsInput: false, attention: null, latestTurn: { runId: 'done', state: 'settled' } } : row) });
  const names = () => buttons().map(label => label.split(',')[0]);
  expect(names()).toEqual(['Test writer', 'Token fixer', 'Docs updater']);
  await act(async () => world.publish(value => value.map(row => row.id === 'agent-docs-updater' ? { ...row, latestTurn: { runId: 'fail', state: 'failed' } } : row)));
  await settle(world.scheduler);
  expect(names()).toEqual(['Test writer', 'Token fixer', 'Docs updater']);
  expect(buttons()[2]).toContain('Failed');
  await fireEvent(screen.getByTestId('agents-sheet'), 'touchStart');
  await act(async () => { jest.advanceTimersByTime(WORK_HOLD_MS); });
  expect(names()).toEqual(['Test writer', 'Token fixer', 'Docs updater']);
  await fireEvent(screen.getByTestId('agents-sheet'), 'touchEnd');
  expect(names()).toEqual(['Docs updater', 'Test writer', 'Token fixer']);
  expect(buttons()[2]).toContain('Done');
  await act(async () => world.publish(value => value.map(row => row.id === 'agent-token-fixer' ? { ...row, needsInput: true, attention: { kind: 'question', title: 'Choose' } } : row)));
  await settle(world.scheduler);
  expect(buttons()[2]).toContain('Asking a question');
  await act(async () => { jest.advanceTimersByTime(WORK_HOLD_MS); });
  expect(names()).toEqual(['Token fixer', 'Docs updater', 'Test writer']);
});

test('new completed agents enter above completed members and activity never reseeds their positions', async () => {
  const world = await show('agent-parent', { rows: settledBelow });
  await act(async () => world.publish(value => {
    const done = value.find(row => row.id === 'agent-token-fixer')!;
    return [...value, { ...done, id: 'new-child', title: 'New child', createdAt: 0, updatedAt: 0 }];
  }));
  await settle(world.scheduler);
  expect(buttons().map(label => label.split(',')[0])).toEqual(['Docs updater', 'Test writer', 'New child', 'Token fixer']);
  await act(async () => world.publish(value => value.map(row => row.id === 'agent-token-fixer' ? { ...row, updatedAt: row.updatedAt + 10000 } : row).reverse()));
  await settle(world.scheduler);
  await act(async () => { jest.advanceTimersByTime(WORK_HOLD_MS * 2); });
  expect(buttons().map(label => label.split(',')[0])).toEqual(['Docs updater', 'Test writer', 'New child', 'Token fixer']);
  await fireEvent(screen.getByTestId('agents-sheet'), 'touchStart');
  await act(async () => world.publish(value => value.filter(row => row.id !== 'new-child')));
  await settle(world.scheduler);
  expect(buttons().map(label => label.split(',')[0])).toEqual(['Docs updater', 'Test writer', 'Token fixer']);
  await fireEvent(screen.getByTestId('agents-sheet'), 'touchCancel');
});

test('Reduce Motion applies priority positions without a hold', async () => {
  jest.spyOn(AccessibilityInfo, 'isReduceMotionEnabled').mockResolvedValue(true);
  const world = await show('agent-parent');
  await act(async () => world.publish(value => value.map(row => row.id === 'agent-token-fixer' ? { ...row, latestTurn: { runId: 'fail', state: 'failed' } } : row)));
  await settle(world.scheduler);
  expect(buttons().map(label => label.split(',')[0])).toEqual(['Token fixer', 'Docs updater', 'Test writer']);
});

// The session sheet holds "Started by". Defect: an agent's agents sheet repeats it.
test("an agent's agents sheet lists only its own agents", async () => {
  await show('agent-token-fixer');
  expect(buttons()).toEqual(['Fixture builder, Asking a question']);
});

test("the sheet keeps Idle and Waiting for you instead of borrowing the feed's words", async () => {
  await show('agent-parent', { rows: value => settledBelow(value).map(row =>
    row.id === 'agent-docs-updater' ? { ...row, attention: { kind: 'unknown', title: 'Needs you' } }
      : row.id === 'agent-token-fixer' ? { ...row, latestTurn: null } : row) });
  expect(buttons()).toContain('Token fixer, Idle');
  expect(buttons()).toContain('Docs updater, Waiting for you');
});

test('an interrupted sheet row without a latest turn sorts as idle, below a completed row', async () => {
  await show('agent-parent', { rows: value => settledBelow(value).map(row =>
    row.id === 'agent-token-fixer' ? { ...row, status: 'interrupted', latestTurn: null }
      : row.id === 'agent-docs-updater' ? { ...row, status: 'idle', needsInput: false, attention: null, latestTurn: { runId: 'done', state: 'settled' } } : row) });
  expect(buttons().map(label => label.split(',')[0])).toEqual(['Test writer', 'Docs updater', 'Token fixer']);
  expect(buttons()).toContain('Token fixer, Idle');
});

// Owner 2026-10-15: "in agent modal - grouping to built-in and minicode ones". Defects: the two
// kinds mix under one heading, a lone kind loses its heading, a run's model shows, or tapping a run
// opens something else.
test('with both kinds the sheet groups Minicode agents and built-in runs', async () => {
  const runs: string[] = [];
  await show('agent-parent', { run: true, onOpenRun: id => runs.push(id) });
  expect(headings()).toEqual(['Agents', 'Minicode', 'Built-in']);
  expect(buttons()).toEqual(['Token fixer, Sub-agent asking', 'Docs updater, Waiting for approval', expect.stringMatching(/^Test writer, /), 'Trace ticket refresh paths, Done']);
  expect(screen.queryByText('Haiku 4.5')).toBeNull();
  expect(screen.queryByText(/Model/)).toBeNull();
  await fireEvent.press(screen.getByRole('button', { name: 'Trace ticket refresh paths, Done' }));
  expect(runs).toEqual(['run-trace']);
});

test('built-in runs alone keep their heading', async () => {
  await show('session-rich');
  expect(headings()).toEqual(['Agents', 'Built-in']);
  expect(buttons()).toEqual(['Correctness review, Done']);
});


test('each sheet row is a Home session row: title at the start, status mark and words at the end', async () => {
  const theme = deriveTheme(DEFAULT_APPEARANCE);
  const world = await show('agent-parent', { run: true, rows: value => ownRow({ backgroundTasks: 1, backgroundAgents: 1 })(value).map(row =>
    row.id === 'agent-test-writer' ? { ...row, status: 'idle' as const, needsInput: false, attention: null, latestTurn: null } : row) });
  for (const name of ['Token fixer', 'Docs updater', 'Test writer', 'Trace ticket refresh paths']) {
    const body = within(rowOf(name)).getByTestId('row-body');
    expect(within(body).getByText(name)).toBeOnTheScreen();
    expect(within(body).queryByText('·')).toBeNull();
    expect(within(body).queryByText(/(\.\.\.|…)$/)).toBeNull();
    expect(within(rowOf(name)).queryByTestId('mascot-rest', { includeHiddenElements: true })).toBeNull();
  }
  expect(StyleSheet.flatten(within(rowOf('Token fixer')).getByTestId('row-body').props.style)).toMatchObject({ flexDirection: 'row' });
  expect(within(rowOf('Token fixer')).getByTestId('working-dot')).toBeOnTheScreen();
  expect(within(rowOf('Token fixer')).getByText('Background agent')).toHaveStyle({ color: theme.working });
  expect(within(rowOf('Docs updater')).getByText('Waiting for approval')).toHaveStyle({ color: theme.needs });
  expect(within(rowOf('Trace ticket refresh paths')).getByTestId('unseen-dot')).toBeOnTheScreen();
  expect(buttons()).toContain('Test writer, Idle');
  expect(screen.queryAllByTestId(/^sheet-dot:/)).toHaveLength(0);
  await act(async () => world.publish(value => value.map(row => row.id === 'agent-test-writer' ? { ...row, latestTurn: { runId: 'fail', state: 'failed' } } : row)));
  await settle(world.scheduler);
  expect(within(rowOf('Test writer')).getByText('Failed')).toBeOnTheScreen();
  expect(screen.queryAllByTestId(/^agent-harness:/)).toHaveLength(0);
  expect(screen.queryByText(/Opus 5.5|Haiku 4.5/)).toBeNull();
});

test('a long running status stays on one line and leaves the title its own line', async () => {
  const path = 'packages/core/src/sessions/transcripts/rendering/agentLiveStatusWithAVeryLongNameIndeed.ts';
  const world = await show('agent-parent', { session: { id: 'agent-test-writer', change: value => ({ ...value, backgroundTasks: [`Reading ${path}`], blocks: [...value.blocks ?? [],
    { id: 'agent-test-writer-wait', role: 'reasoning', text: 'Wait for the watcher.' }] }) } });
  await settle(world.scheduler, WORK_HOLD_MS);
  await act(async () => { jest.advanceTimersByTime(WORK_HOLD_MS); });
  const row = rowOf('Test writer');
  expect(row.props.accessibilityLabel).toBe(`Test writer, Background command · Reading ${path}`);
  expect(within(row).getByText('Test writer')).toHaveProp('numberOfLines', 1);
  expect(within(row).getByText(`Background command · Reading ${path}`)).toHaveProp('numberOfLines', 1);
  expect(StyleSheet.flatten(within(row).getByTestId('row-status').props.style)).toMatchObject({ maxWidth: '52%' });
});
