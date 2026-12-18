import 'expo';
import '../app/runtime';
import { act, fireEvent, screen, within } from '@testing-library/react-native';
import { StyleSheet } from 'react-native';
import type { AgentMessage, Block, HostSession } from '@minicode/protocol';
import { navigationRef } from '../app/AppNavigator';
import { loadPrefsSync } from '../data/prefs';
import { disposeMachineData } from '../data/sourceData';
import { launchChat } from '../testing/chatWorld';
import { settle } from '../testing/home';

const T = 1791460500000;
const NOTES = 'project-notes';
beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

test('intervened children keep their original rows', async () => {
  const world = await launchChat({}, { scenario: 'agents' });
  await world.openChat('agent-intervention-parent', NOTES);
  const rows = within(screen.getByTestId('agents:0'));
  for (const name of ['User-directed check, Answered you', 'Stopped check, Stopped by you', 'Settings check, Effort changed by you']) {
    expect(rows.getByRole('button', { name })).toBeOnTheScreen();
  }
  expect(rows.queryByRole('button', { name: /^Archived check/ })).toBeNull();
  const deleted = rows.getByLabelText('Deleted check, Deleted by you');
  expect(deleted.props.accessibilityRole).not.toBe('button');
  expect(rows.queryByRole('button', { name: /Deleted check/ })).toBeNull();
  expect(world.subscribes.some(item => item.topic === 'session' && (item.params as { sessionId?: string }).sessionId === 'agent-intervention-deleted')).toBe(false);
});

test("the parent's row tracks a user message, configure and stop without adding a second child row", async () => {
  const world = await launchChat({}, { scenario: 'agents' });
  await world.openChat('agent-intervention-parent', NOTES);
  const id = 'agent-intervention-user';
  await act(async () => { await world.source.call('sessions.send', { sessionId: id, text: 'Check my other change' }); });
  await settle(world.scheduler);
  expect(screen.getByRole('button', { name: /^User-directed check, Messaged by you,/ })).toBeOnTheScreen();
  await act(async () => { await world.source.call('sessions.configure', { sessionId: id, harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised', modelSettings: { effort: 'high' } }); });
  await settle(world.scheduler);
  expect(screen.getByRole('button', { name: /^User-directed check, Effort changed by you,/ })).toBeOnTheScreen();
  // Action clocks use milliseconds; the later stop must not tie the settings save.
  await settle(world.scheduler, 1);
  await act(async () => { await world.source.call('sessions.cancel', { sessionId: id }); });
  await settle(world.scheduler);
  expect(screen.getByRole('button', { name: 'User-directed check, Stopped by you' })).toBeOnTheScreen();
  expect(within(screen.getByTestId('agents:0')).getAllByText('User-directed check')).toHaveLength(1);
});

test('a freshly opened parent with only deleted children still discovers their non-tappable rows', async () => {
  const world = await launchChat({}, { scenario: 'agents' });
  for (const kind of ['user', 'stop', 'settings', 'archive']) {
    await act(async () => { await world.source.call('sessions.delete', { projectId: NOTES, sessionId: `agent-intervention-${kind}` }); });
  }
  await world.openChat('agent-intervention-parent', NOTES);
  const rows = within(screen.getByTestId('agents:0'));
  expect(rows.getAllByText('Deleted by you')).toHaveLength(5);
  expect(rows.queryByRole('button', { name: /Deleted by you/ })).toBeNull();
});

const notice = (from: string): AgentMessage => ({
  version: 1, kind: 'notice', action: 'configure', change: { kind: 'modelSetting', key: 'effort', to: 'high' },
  policy: 'passive', from, to: 'agent-parent', body: 'The user changed the effort.',
});
const parent = (messages: AgentMessage[], queued = false, paused = false): HostSession => ({
  app: 'minicode', projectId: 'project-atlas', revision: 1, createdAt: T, updatedAt: T + 40000, status: 'idle',
  session: { id: 'agent-parent', cwd: '/Users/demo/code/atlas', harness: 'claude', model: 'claude:opus-5-5', modelSettings: {}, runtimeMode: 'supervised', title: 'Parent',
    blocks: [
      { id: 'task', role: 'user', text: 'Start the worker', startedAt: T + 1000, turn: { runId: 'task', state: 'settled' } },
      ...queued ? [] : [
        { id: 'notice', role: 'user' as const, text: '<minicode>', agentMessages: messages, startedAt: T + 30000, turn: { runId: 'reaction', state: 'settled' as const } },
        { id: 'reaction', role: 'assistant' as const, text: 'I will account for the new effort.' },
      ],
    ],
    ...queued ? { ...(paused ? { queueStatus: 'paused' as const } : {}), queuedMessages: [{ id: 'pending', text: '<minicode>', agentMessages: messages, attachments: [], followUp: 'steer' as const }] } : {},
  },
});

test('passive notices stay reports, suppressing rowed senders without losing the reaction turn', async () => {
  const world = await launchChat({ 'agent-parent': () => parent([notice('agent-token-fixer'), notice('unknown')]) }, { scenario: 'agents' });
  await world.openChat('agent-parent', 'project-atlas');
  expect(screen.queryByRole('button', { name: /^Report from Token fixer/ })).toBeNull();
  expect(screen.getByRole('button', { name: 'Report from another session, Effort changed by you' })).toBeOnTheScreen();
  expect(screen.getByText('I will account for the new effort.')).toBeOnTheScreen();
  expect(within(screen.getByTestId('turn:user:notice')).queryByTestId('incoming-bubble')).toBeNull();
});

test('work between hidden outcomes takes no empty space and the turn keeps one footer', async () => {
  const outcome = (id: string): Block => ({
    id, role: 'user', text: 'Child finished',
    agentMessages: [{ version: 1, kind: 'outcome', status: 'settled', from: 'agent-token-fixer', to: 'agent-parent', body: 'Child finished' }],
  });
  const world = await launchChat({ 'agent-parent': () => {
    const value = parent([]);
    value.session.blocks = [
      { id: 'prompt', role: 'user', text: 'Check the theme', startedAt: T, durationMs: 65_000, turn: { runId: 'run', state: 'settled' } },
      { id: 'progress', role: 'assistant', text: 'I checked the theme.' },
      outcome('outcome-1'),
      { id: 'tool', role: 'tool', title: 'Bash', kind: 'execute', status: 'completed', preview: { kind: 'shell', command: 'pnpm test' } },
      outcome('outcome-2'),
      { id: 'reason', role: 'reasoning', text: 'Summarize the result' },
      outcome('outcome-3'),
      { id: 'reply', role: 'assistant', text: 'The theme passed.' },
    ];
    return value;
  } }, { scenario: 'agents' });
  await world.openChat('agent-parent', 'project-atlas');
  for (const id of ['user:outcome-1', 'agent:outcome-1', 'user:outcome-2', 'agent:outcome-2', 'user:outcome-3']) {
    const gap = StyleSheet.flatten(screen.getByTestId(`turn:${id}`).props.style);
    expect(gap?.paddingTop).toBeUndefined();
    expect(gap?.paddingBottom).toBeUndefined();
  }
  expect(screen.getByText('I checked the theme.')).toBeOnTheScreen();
  const end = within(screen.getByTestId('turn:agent:outcome-3'));
  expect(end.getByText('The theme passed.')).toBeOnTheScreen();
  expect(within(end.getByTestId('turn-footer')).getByText('Worked for 1m 5s')).toBeOnTheScreen();
  expect(screen.getAllByTestId('turn-footer')).toHaveLength(1);
});

test.each([false, true])('a rowed passive notice waiting in an idle queue shows only while paused (%s)', async paused => {
  const world = await launchChat({ 'agent-parent': () => parent([notice('agent-token-fixer')], true, paused) }, { scenario: 'agents' });
  await world.openChat('agent-parent', 'project-atlas');
  const transcript = within(screen.getByTestId('transcript'));
  expect(!!transcript.queryByRole('button', { name: /^Report from Token fixer/ })).toBe(paused);
  expect(!!transcript.queryByRole('button', { name: 'Discard' })).toBe(paused);
  expect(!!transcript.queryByTestId('pending-agent-messages')).toBe(paused);
});

test('actor and turn provenance attribute interleaved parent and user input without parsing their text', async () => {
  const child = (): HostSession => ({
    app: 'minicode', projectId: 'project-atlas', revision: 1, status: 'idle', createdAt: T, updatedAt: T + 40000,
    session: { id: 'agent-token-fixer', parentSessionId: 'agent-parent', cwd: '/Users/demo/code/atlas', title: 'Token fixer',
      harness: 'claude', model: 'claude:opus-5-5', modelSettings: {}, runtimeMode: 'supervised', blocks: [
        { id: 'parent', role: 'user', text: 'Do the parent task', turn: { runId: 'parent', state: 'settled', provenance: { initiatedBy: { kind: 'agent', sessionId: 'agent-parent' }, exchangeId: 'parent' } } },
        { id: 'my-steer', role: 'user', actor: { kind: 'user' }, text: '<minicode kind="task">This is mine</minicode>' },
        { id: 'user', role: 'user', actor: { kind: 'user' }, text: 'My next turn', turn: { runId: 'user', state: 'settled', provenance: { initiatedBy: { kind: 'user' }, exchangeId: 'user' } } },
        { id: 'parent-steer', role: 'user', actor: { kind: 'agent', sessionId: 'agent-parent' }, text: 'And the parent adds this' },
      ] },
  });
  const world = await launchChat({ 'agent-token-fixer': child }, { scenario: 'agents' });
  await world.openChat('agent-token-fixer', 'project-atlas');
  for (const id of ['parent', 'parent-steer']) {
    const turn = within(screen.getByTestId(`turn:user:${id}`));
    expect(turn.getByTestId('incoming-bubble')).toBeOnTheScreen();
    expect(turn.getByRole('button', { name: 'Message from Harden token refresh' })).toBeOnTheScreen();
  }
  for (const id of ['my-steer', 'user']) {
    const turn = within(screen.getByTestId(`turn:user:${id}`));
    expect(turn.getByTestId('user-bubble')).toBeOnTheScreen();
    expect(turn.queryByTestId('incoming-bubble')).toBeNull();
  }
  await fireEvent.press(within(screen.getByTestId('turn:user:parent')).getByRole('button', { name: 'Message from Harden token refresh' }));
  expect(navigationRef.getCurrentRoute()?.params).toMatchObject({ sessionId: 'agent-parent', projectId: 'project-atlas' });
});

test('a shared native spawn renders each child as its own row and opens the selected native record', async () => {
  const value = (): HostSession => {
    const base = parent([]);
    return { ...base, session: { ...base.session, nativeAgents: ['one', 'two'].map(id => ({ id, name: `Native ${id}`, profile: 'stop_only', availability: 'addressable', sourceCallIds: ['shared-call'], execution: { id: `exec-${id}`, state: 'running' } })), blocks: [
      { id: 'task', role: 'user', text: 'Start both reviewers', startedAt: T + 1000, turn: { runId: 'root', state: 'settled' } },
      { id: 'spawn', role: 'tool', callId: 'shared-call', title: 'Review both paths', kind: 'agent', status: 'in_progress', agentRun: { name: 'Review both paths', steps: [] } },
    ] } };
  };
  const world = await launchChat({ 'agent-parent': value }, { scenario: 'agents' });
  await world.openChat('agent-parent', 'project-atlas');
  const rows = within(screen.getByTestId('agents:0'));
  expect(rows.getByRole('button', { name: /^Native one,/ })).toBeOnTheScreen();
  await fireEvent.press(rows.getByRole('button', { name: /^Native two,/ }));
  expect(navigationRef.getCurrentRoute()?.params).toMatchObject({ sessionId: 'agent-parent', runId: 'two' });
  expect(screen.getByRole('header', { name: 'Native two' })).toBeOnTheScreen();
});
