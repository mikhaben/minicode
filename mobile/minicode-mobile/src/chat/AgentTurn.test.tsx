import 'expo';
import '../app/runtime';
import { act, fireEvent, screen, within } from '@testing-library/react-native';
import type { Block, HostSession } from '@minicode/protocol';
import { loadPrefsSync } from '../data/prefs';
import { disposeMachineData } from '../data/sourceData';
import { launchChat } from '../testing/chatWorld';
import { KINDS_CWD } from '../testing/transcriptKinds';
import { settle } from '../testing/home';

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

function wakeSession(backgroundTasks: string[] = []): HostSession {
  const blocks: Block[] = [
    { id: 'ask', role: 'user', text: 'Run the auth tests', turn: { runId: 'run-ask', state: 'settled' }, startedAt: 1000, durationMs: 2000 },
    { id: 'started', role: 'assistant', text: 'The tests run in the background.' },
    { id: 'woke', role: 'user', text: '', wake: { reason: 'background', summary: 'Background command "pnpm test" failed (exit code 1)\nFAIL src/auth.test.ts' }, turn: { runId: 'run-woke', state: 'settled' }, startedAt: 5000, durationMs: 3000 },
    { id: 'fixed', role: 'assistant', text: 'Fixed the failing test.' },
  ];
  return {
    app: 'minicode', projectId: 'project-minicode', revision: 1, createdAt: 0, updatedAt: 0, status: 'idle',
    session: { id: 'wake', cwd: KINDS_CWD, harness: 'pi', model: 'pi:default', modelSettings: {}, runtimeMode: 'supervised', title: 'Wake', blocks, backgroundTasks },
  };
}

// Backend W1, W10. Defects: a wake renders as an empty bubble, merges into the reply before it,
// spills its summary's later lines, or an idle chat still waiting on background work shows no line,
// or that line spells out the command, which crowds the model out of a phone's line (owner, 2026-10-29).
test('a wake turn opens with one quiet line and no bubble, and an idle chat waits on its background tasks', async () => {
  const world = await launchChat({ wake: () => wakeSession(['pnpm dev']) });
  await world.openChat('wake');
  expect(screen.queryByTestId('turn:user:woke')).not.toBeOnTheScreen();
  const turn = screen.getByTestId('turn:agent:woke');
  expect(within(turn).getByTestId('wake')).toHaveTextContent('Background task finished · Background command "pnpm test" failed (exit code 1)');
  expect(screen.queryByText(/FAIL src/)).not.toBeOnTheScreen();
  expect(within(turn).getByText('Fixed the failing test.')).toBeOnTheScreen();
  expect(within(turn).queryByTestId('work-row')).not.toBeOnTheScreen();
  expect(within(screen.getByTestId('work-row')).getByText('Background command…')).toBeOnTheScreen();
  expect(screen.queryByText(/pnpm dev/)).not.toBeOnTheScreen();
  expect(screen.getAllByTestId('work-row')).toHaveLength(1);
});

test('a chat with no background work left ends its wake turn with its reply alone', async () => {
  const world = await launchChat({ wake: () => wakeSession() });
  await world.openChat('wake');
  expect(within(screen.getByTestId('turn:agent:woke')).getByTestId('wake')).toBeOnTheScreen();
  expect(screen.queryByTestId('work-row')).not.toBeOnTheScreen();
});

function visualSession(value = 9, revision = 1): HostSession {
  const blocks: Block[] = [
    { id: 'ask', role: 'user', text: 'How did the gate do?', turn: { runId: 'run-ask', state: 'settled' }, startedAt: 1000, durationMs: 2000 },
    { id: 'before', role: 'assistant', text: 'Here is what the last run measured.' },
    { id: 'gate', role: 'visual', title: 'Gate time', revision, blocks: [{ kind: 'meters', meters: [{ label: 'Native gate', value, max: 12 }] }] },
    { id: 'after', role: 'assistant', text: 'It is down 48s.' },
  ];
  return {
    app: 'minicode', projectId: 'project-minicode', revision, createdAt: 0, updatedAt: 0, status: 'idle',
    session: { id: 'visual', cwd: KINDS_CWD, harness: 'pi', model: 'pi:default', modelSettings: {}, runtimeMode: 'supervised', title: 'Visual', blocks },
  };
}

test('a visual draws in the reply between the prose before and after it, and a revision redraws it in place', async () => {
  const world = await launchChat({ visual: () => visualSession() });
  await world.openChat('visual');
  const turn = screen.getByTestId('turn:agent:ask');
  const shown = within(turn).getByTestId('visual-gate');
  expect(shown.props.accessibilityLabel).toBe('Gate time. Native gate 75%.');
  const order = within(turn).getAllByText(/Here is what|It is down/).map(node => node.props.children);
  expect(order).toEqual(['Here is what the last run measured.', 'It is down 48s.']);
  await act(async () => { world.resnapshot(visualSession(6, 2), 'c2', 'visual'); });
  await settle(world.scheduler);
  expect(within(screen.getByTestId('turn:agent:ask')).getAllByTestId('visual-gate')).toHaveLength(1);
  expect(screen.getByTestId('visual-gate').props.accessibilityLabel).toBe('Gate time. Native gate 50%.');
});

test('a revised agent layout replaces the meter with a stacked chart and drawing inside the same turn', async () => {
  const world = await launchChat({ visual: () => visualSession() });
  await world.openChat('visual');
  const next = visualSession(6, 2);
  const visual = next.session.blocks?.find(block => block.role === 'visual');
  if (visual?.role !== 'visual') throw new Error('Missing gate visual');
  visual.blocks = [{ kind: 'row', blocks: [
    { kind: 'chart', type: 'area', labels: ['Mon', 'Tue'], series: [{ name: 'Minutes', values: [9, 6] }] },
    { kind: 'svg', svg: '<svg viewBox="0 0 120 40"><text x="5" y="20" fill="var(--text)">Build times</text></svg>' },
  ] }];
  await act(async () => { world.resnapshot(next, 'c2', 'visual'); });
  await settle(world.scheduler);
  const card = within(screen.getByTestId('turn:agent:ask')).getByTestId('visual-gate');
  await fireEvent(card, 'layout', { nativeEvent: { layout: { width: 339, height: 0, x: 0, y: 0 } } });
  expect(within(card).queryByTestId('visual-meter')).toBeNull();
  expect(within(card).getByTestId('visual-row')).toHaveStyle({ flexDirection: 'column' });
  expect(within(card).getByTestId('visual-line')).toBeOnTheScreen();
  expect(JSON.stringify(screen.toJSON())).toContain('"content":"Build times"');
});
