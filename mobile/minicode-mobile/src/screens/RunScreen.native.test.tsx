import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import type { NativeStackScreenProps } from '@react-navigation/native-stack';
import { HostError, type HostDataSource, type SubscriptionHandlers, type TopicParams } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { HostSession, NativeAgent, NativeControlProfile } from '@minicode/protocol';
import type { Routes } from '../app/types';
import { disposeMachineData } from '../data/sourceData';
import { ChatHarness, DEMO } from '../testing/chat';
import { settle } from '../testing/home';
import { serveDemo } from '../testing/machines';
import { RunScreen } from './RunScreen';

const native = (profile: NativeControlProfile = 'stop_only'): NativeAgent => ({
  id: 'na-worker', name: 'Native worker', sourceCallIds: ['native-call'], profile, availability: 'addressable',
  execution: { id: 'ne-first', state: 'running', startedAt: 1000 },
});

/** Native lifecycle observations and command receipts, without a harness process. */
async function show(agent: NativeAgent, lostAck = false, siblings: NativeAgent[] = []) {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'agents', scheduler });
  const subscriptions = new Set<SubscriptionHandlers<'session'>>();
  const calls: { method: string; params: unknown; commandId?: string }[] = [];
  let current: HostSession | undefined;
  let lose = lostAck;
  serveDemo(Object.assign(Object.create(source) as HostDataSource, {
    call: (async (method, params, options) => {
      calls.push({ method, params, commandId: options?.commandId });
      if (!method.startsWith('sessions.nativeAgents.')) return source.call(method, params, options);
      if (lose) { lose = false; throw new HostError('Acknowledgment lost', { kind: 'disconnected', uncertain: true }); }
      return { commandId: options?.commandId ?? 'receipt', sessionId: 'agent-parent', revision: 2 };
    }) as HostDataSource['call'],
    subscribe: ((topic, params, handlers, options) => {
      if (topic !== 'session' || (params as TopicParams<'session'>).sessionId !== 'agent-parent') return source.subscribe(topic, params, handlers, options);
      const own = handlers as SubscriptionHandlers<'session'>;
      subscriptions.add(own);
      const subscription = source.subscribe('session', params as TopicParams<'session'>, { ...own, snapshot: (sync, cursor) => {
        if (sync.kind !== 'snapshot') return own.snapshot(sync, cursor);
        current = { ...sync.value, status: 'idle', runId: null, session: { ...sync.value.session, busy: false, nativeAgents: [agent, ...siblings], blocks: [
          { id: 'ask', role: 'user', text: 'Start the worker', startedAt: 1000, turn: { runId: 'root', state: 'settled' } },
          { id: 'tool-row', role: 'tool', callId: 'native-call', kind: 'task', title: 'Task: Worker brief', status: 'in_progress', agentRun: { name: 'Worker brief', model: 'claude-haiku-4-5', steps: [] } },
        ] } };
        own.snapshot({ kind: 'snapshot', value: current }, cursor);
      } }, options);
      return { ...subscription, close() { subscriptions.delete(own); subscription.close(); } };
    }) as HostDataSource['subscribe'],
  }));
  const props = { route: { key: 'native-run', name: 'Run', params: { machine: DEMO, sessionId: 'agent-parent', runId: agent.id } }, navigation: {} } as unknown as NativeStackScreenProps<Routes, 'Run'>;
  const view = await render(<ChatHarness sessionId="agent-parent" projectId="project-atlas"><RunScreen {...props} /></ChatHarness>);
  await settle(scheduler);
  return {
    ...view, calls,
    open: async (runId: string) => {
      await view.rerender(<ChatHarness sessionId="agent-parent" projectId="project-atlas"><RunScreen {...props} route={{ ...props.route, params: { ...props.route.params, runId } }} /></ChatHarness>);
      await settle(scheduler);
    },
    update: async (next: NativeAgent, removeTrail = false) => {
      await act(async () => {
        current = { ...current!, revision: current!.revision + 1, session: { ...current!.session, nativeAgents: current!.session.nativeAgents!.map(item => item.id === next.id ? next : item), ...(removeTrail ? { blocks: [] } : {}) } };
        for (const own of subscriptions) own.snapshot({ kind: 'snapshot', value: current }, String(current.revision));
      });
      await settle(scheduler);
    },
  };
}

beforeEach(() => { jest.useFakeTimers(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

test.each(['read_only', 'unknown'] as const)('%s cannot acquire controls from the parent harness or tool status', async profile => {
  await show(native(profile));
  expect(screen.queryByRole('button', { name: 'Stop' })).toBeNull();
  expect(screen.queryByLabelText('Message')).toBeNull();
});

// Owner 2026-10-26 (mock subagent-pill 01). Defects: the reported effort drops out of the runtime
// words, the session's own effort stands in for it, or Stop leaves the pill.
test('one pill holds the harness, model, reported effort and Stop', async () => {
  await show({ ...native(), effort: 'high' });
  const pill = screen.getByTestId('agent-runtime');
  expect(pill).toHaveTextContent('Claude Code · Haiku 4.5 · High');
  expect(within(pill).getByRole('button', { name: 'Stop' })).toBeOnTheScreen();
  disposeMachineData();
  await show(native('read_only'));
  expect(screen.getByTestId('agent-runtime')).toHaveTextContent('Claude Code · Haiku 4.5');
});

test('Stop targets the native execution while the parent is idle, never the parent turn', async () => {
  const world = await show(native());
  expect(screen.getByRole('header', { name: 'Native worker' })).toBeOnTheScreen();
  expect(screen.getByTestId('run-line')).toBeOnTheScreen();
  expect(screen.queryByLabelText('Message')).toBeNull();
  await fireEvent.press(screen.getByRole('button', { name: 'Stop' }));
  expect(world.calls.filter(call => call.method.startsWith('sessions.nativeAgents.'))).toMatchObject([
    { method: 'sessions.nativeAgents.stop', params: { sessionId: 'agent-parent', agentId: 'na-worker', executionId: 'ne-first' } },
  ]);
  expect(world.calls.some(call => call.method === 'sessions.cancel')).toBe(false);
  expect(screen.getByRole('button', { name: 'Stop' })).toBeDisabled();
});

test.each(['running_steer', 'direct_conversation'] as const)('%s sends literal text with steer intent and no parent configuration', async profile => {
  const world = await show(native(profile));
  const text = '/compact\nKeep <minicode> as text';
  await fireEvent.changeText(screen.getByLabelText('Message'), text);
  await fireEvent.press(screen.getByRole('button', { name: 'Steer' }));
  expect(world.calls.filter(call => call.method.startsWith('sessions.nativeAgents.'))).toMatchObject([
    { method: 'sessions.nativeAgents.message', params: { sessionId: 'agent-parent', agentId: 'na-worker', executionId: 'ne-first', intent: 'steer', text } },
  ]);
  expect(screen.getByLabelText('Message')).toHaveDisplayValue(text);
  expect(world.calls.some(call => ['sessions.configure', 'sessions.compact', 'sessions.send', 'sessions.steer'].includes(call.method))).toBe(false);
  expect(screen.queryByRole('button', { name: 'Attach' })).toBeNull();
  expect(screen.queryByRole('button', { name: /Model|Effort|Access|Harness/ })).toBeNull();
  const command = world.calls.find(call => call.method === 'sessions.nativeAgents.message')!;
  await world.update({ ...native(profile), lastOperation: { action: 'steer', actor: { kind: 'user' }, admission: 'accepted', at: 2000, executionId: 'ne-first', operationId: command.commandId!, reportedBy: 'harness' } });
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('');
});

test('a finished direct conversation starts after its recorded execution; running-steer cannot resume it', async () => {
  const agent = { ...native('direct_conversation'), execution: { id: 'ne-ended', state: 'settled' as const, startedAt: 1000, endedAt: 2000 } };
  const world = await show(agent);
  expect(screen.queryByRole('button', { name: 'Stop' })).toBeNull();
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Another pass');
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  expect(world.calls.find(call => call.method === 'sessions.nativeAgents.message')?.params).toEqual({ sessionId: 'agent-parent', agentId: 'na-worker', executionId: 'ne-ended', intent: 'start', text: 'Another pass' });
  await world.update({ ...agent, profile: 'running_steer' });
  expect(screen.queryByLabelText('Message')).toBeNull();
});

test.each([
  ['process_gone', 'Process ended'], ['unaddressable', 'Not addressable'], ['unknown', 'Availability unknown'],
] as const)('%s names the unavailable binding and disables the reduced controls', async (availability, label) => {
  await show({ ...native('running_steer'), availability });
  expect(screen.getByTestId('run-line').props.accessibilityLabel).toContain(label);
  expect(screen.getByRole('button', { name: 'Stop' })).toBeDisabled();
  expect(screen.getByRole('button', { name: 'Steer' })).toBeDisabled();
  expect(screen.getByLabelText('Message')).toHaveProp('editable', false);
});

test.each(['requested', 'uncertain', 'refused', 'accepted'] as const)('a real Stop receiving %s keeps its execution truthful and permits a later Stop once resolved', async admission => {
  const world = await show(native());
  await fireEvent.press(screen.getByRole('button', { name: 'Stop' }));
  const command = world.calls.find(call => call.method === 'sessions.nativeAgents.stop')!;
  await world.update({ ...native(), lastOperation: { action: 'stop', admission, at: 2000, actor: { kind: 'user' }, executionId: 'ne-first', operationId: command.commandId!, reportedBy: 'harness' } });
  expect(screen.getByTestId('run-line').props.accessibilityLabel).toContain(`Stop ${admission}`);
  if (admission === 'requested') expect(screen.getByRole('button', { name: 'Stop' })).toBeDisabled();
  else {
    expect(screen.getByRole('button', { name: 'Stop' })).toBeEnabled();
    await fireEvent.press(screen.getByRole('button', { name: 'Stop' }));
    const calls = world.calls.filter(call => call.method === 'sessions.nativeAgents.stop');
    expect(calls).toHaveLength(2);
    expect(calls[1].commandId).not.toBe(calls[0].commandId);
    expect(calls[1].params).toEqual(calls[0].params);
  }
  expect(screen.queryByText('Stopped by you')).toBeNull();
});

test('a native approval resolves its own request while no parent turn runs', async () => {
  const command = "find /work -name '*.md' -delete";
  const world = await show({ ...native(), execution: { id: 'ne-first', state: 'waiting' }, interactions: [{ kind: 'approval', executionId: 'ne-first', requestId: 'approval', title: 'Find *.md', command }] });
  expect(screen.getByText(command)).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Allow' }));
  expect(world.calls.find(call => call.method === 'sessions.nativeAgents.approve')?.params).toEqual({ sessionId: 'agent-parent', agentId: 'na-worker', executionId: 'ne-first', requestId: 'approval', decision: 'allow' });
  expect(world.calls.some(call => call.method === 'sessions.approve')).toBe(false);
  expect(screen.getByRole('button', { name: 'Allow' })).toBeDisabled();
});

test('a native question answers the waiting execution, never an unrelated parent or replacement run', async () => {
  const agent: NativeAgent = { ...native(), execution: { id: 'ne-first', state: 'waiting' }, interactions: [{ kind: 'question', executionId: 'ne-first', requestId: 'question', title: 'Pick a path', questions: [{ id: 'path', prompt: 'Which path?', multiSelect: false, allowCustom: false, options: [{ id: 'safe', label: 'Safe' }] }] }] };
  const world = await show(agent);
  await fireEvent.press(screen.getByRole('radio', { name: 'Safe' }));
  await fireEvent.press(screen.getByRole('button', { name: 'Continue' }));
  expect(world.calls.find(call => call.method === 'sessions.nativeAgents.answer')?.params).toEqual({ sessionId: 'agent-parent', agentId: 'na-worker', executionId: 'ne-first', requestId: 'question', reply: { kind: 'answered', answers: { path: ['safe'] } } });
  expect(world.calls.some(call => call.method === 'sessions.answer')).toBe(false);
  await world.update({ ...agent, execution: { id: 'ne-replacement', state: 'running' } });
  expect(screen.queryByRole('radio', { name: 'Safe' })).toBeNull();
});

test('lost message acknowledgment preserves the draft and retries only the original native command', async () => {
  const world = await show(native('running_steer'), true);
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Do not lose me');
  await fireEvent.press(screen.getByRole('button', { name: 'Steer' }));
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('Do not lose me');
  expect(screen.getByRole('button', { name: 'Steer' })).toBeEnabled();
  await fireEvent.press(screen.getByRole('button', { name: 'Retry original command' }));
  const sent = world.calls.filter(call => call.method === 'sessions.nativeAgents.message');
  expect(sent).toHaveLength(2);
  expect(sent[1]).toEqual(sent[0]);
});

test.each(['Finish the sidebar', ''] as const)('native Send takes the last keyboard edit before it rerenders: %j', async text => {
  const agent = { ...native('direct_conversation'), execution: { id: 'ne-ended', state: 'settled' as const, startedAt: 1000, endedAt: 2000 } };
  const world = await show(agent);
  const field = screen.getByLabelText('Message');
  await fireEvent(field, 'focus');
  await fireEvent.changeText(field, 'Finish the sideb');
  const button = screen.getByRole('button', { name: 'Send' });
  await act(async () => {
    field.props.onChangeText(text);
    await fireEvent.press(button);
  });
  const sent = world.calls.filter(call => call.method === 'sessions.nativeAgents.message');
  expect(sent.map(call => call.params)).toEqual(text ? [{ sessionId: 'agent-parent', agentId: agent.id, executionId: 'ne-ended', intent: 'start', text }] : []);
  expect(screen.getByLabelText('Message')).toBe(field);
  expect(field).toHaveDisplayValue(text);
  if (text) await world.update({ ...agent, lastOperation: { action: 'start', actor: { kind: 'user' }, admission: 'accepted', at: 3000, executionId: 'ne-ended', operationId: sent[0]!.commandId!, reportedBy: 'harness' } });
  expect(field).toHaveDisplayValue('');
});

test('a later typed draft survives acceptance of the sent message and a replacement execution never inherits the old Stop', async () => {
  const world = await show(native('running_steer'));
  await fireEvent.changeText(screen.getByLabelText('Message'), 'First message');
  await fireEvent.press(screen.getByRole('button', { name: 'Steer' }));
  expect(screen.getByRole('button', { name: 'Steer' })).toBeDisabled();
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Keep the next draft');
  const command = world.calls.find(call => call.method === 'sessions.nativeAgents.message')!;
  await world.update({ ...native('running_steer'), lastOperation: { action: 'steer', actor: { kind: 'user' }, admission: 'accepted', at: 2000, executionId: 'ne-first', operationId: command.commandId!, reportedBy: 'harness' } });
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('Keep the next draft');
  await world.update({ ...native('running_steer'), execution: { id: 'ne-replacement', state: 'running' } });
  await fireEvent.press(screen.getByRole('button', { name: 'Stop' }));
  expect(world.calls.find(call => call.method === 'sessions.nativeAgents.stop')?.params).toEqual({ sessionId: 'agent-parent', agentId: 'na-worker', executionId: 'ne-replacement' });
});

test('an uncertain native answer stays recoverable after its request leaves the current execution', async () => {
  const agent: NativeAgent = { ...native(), execution: { id: 'ne-first', state: 'waiting' }, interactions: [{ kind: 'approval', executionId: 'ne-first', requestId: 'approval', title: 'Run the check?' }] };
  const world = await show(agent, true);
  await fireEvent.press(screen.getByRole('button', { name: 'Allow' }));
  await world.update({ ...agent, interactions: [], execution: { id: 'ne-replacement', state: 'running' } });
  expect(screen.queryByRole('button', { name: 'Allow' })).toBeNull();
  await fireEvent.press(screen.getByRole('button', { name: 'Retry original command' }));
  const sent = world.calls.filter(call => call.method === 'sessions.nativeAgents.approve');
  expect(sent).toHaveLength(2);
  expect(sent[1]).toEqual(sent[0]);
});

test('siblings of one native call open and Stop their own execution, and an edited-away trail leaves the selected record controllable', async () => {
  const sibling: NativeAgent = { ...native(), id: 'na-sibling', name: 'Sibling worker', execution: { id: 'ne-sibling', state: 'running' } };
  const world = await show(native(), false, [sibling]);
  await world.open(sibling.id);
  expect(screen.getByRole('header', { name: 'Sibling worker' })).toBeOnTheScreen();
  await world.update(sibling, true);
  expect(screen.queryByText('This run is no longer in its session')).toBeNull();
  expect(screen.queryByTestId('run-brief')).toBeNull();
  expect(screen.getByRole('header', { name: 'Sibling worker' })).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Stop' }));
  expect(world.calls.find(call => call.method === 'sessions.nativeAgents.stop')?.params).toEqual({ sessionId: 'agent-parent', agentId: 'na-sibling', executionId: 'ne-sibling' });
});

test('an uncertain message cannot lock a native approval or a fresh Stop and is never replayed by those actions', async () => {
  const agent: NativeAgent = { ...native('running_steer'), interactions: [{ kind: 'approval', executionId: 'ne-first', requestId: 'approval', title: 'Run the check?' }] };
  const world = await show(agent, true);
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Keep this draft');
  await fireEvent.press(screen.getByRole('button', { name: 'Steer' }));
  expect(screen.getByRole('button', { name: 'Allow' })).toBeEnabled();
  expect(screen.getByRole('button', { name: 'Stop' })).toBeEnabled();
  await fireEvent.press(screen.getByRole('button', { name: 'Allow' }));
  await fireEvent.press(screen.getByRole('button', { name: 'Stop' }));
  expect(world.calls.filter(call => call.method === 'sessions.nativeAgents.message')).toHaveLength(1);
  expect(world.calls.find(call => call.method === 'sessions.nativeAgents.approve')?.params).toMatchObject({ agentId: agent.id, executionId: 'ne-first', requestId: 'approval' });
  expect(world.calls.find(call => call.method === 'sessions.nativeAgents.stop')?.params).toMatchObject({ agentId: agent.id, executionId: 'ne-first' });
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('Keep this draft');
});
