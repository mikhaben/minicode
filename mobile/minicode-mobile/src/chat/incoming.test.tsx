import 'expo';
import '../app/runtime';
import { act, fireEvent, screen, within } from '@testing-library/react-native';
import { StyleSheet } from 'react-native';
import * as Clipboard from 'expo-clipboard';
import type { AgentMessage, Block, HostSession, PendingQuestion } from '@minicode/protocol';
import { navigationRef } from '../app/AppNavigator';
import { loadPrefsSync } from '../data/prefs';
import { disposeMachineData } from '../data/sourceData';
import { launchChat } from '../testing/chatWorld';
import { presentSheets, settle } from '../testing/home';

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

const CWD = '/Users/demo/code/minicode';
/** A report from `session-rich`, which the demo machine lists as "Polish the session sidebar". */
const report: AgentMessage = { version: 1, kind: 'outcome', status: 'settled', from: 'session-rich', to: 'parent', body: 'Status: DONE\n\nResearch is **ready**.\n\nThe sidebar keeps its width.' };
const raw = `<minicode kind="outcome" from="session-rich">\n${report.body}\n</minicode>`;
/**
 * A running parent whose queue holds the user's own messages around an incoming report; once
 * `delivered`, the report has started its turn and the parent replied.
 */
function parent(delivered = false, change: (value: HostSession) => HostSession = value => value): HostSession {
  return change({
    app: 'minicode', projectId: 'project-minicode', revision: delivered ? 2 : 1, createdAt: 0, updatedAt: 0, status: delivered ? 'idle' : 'running', ...(delivered ? {} : { runId: 'first' }),
    session: {
      id: 'parent', cwd: CWD, harness: 'claude', model: 'claude:opus-5-5', modelSettings: {}, runtimeMode: 'supervised', title: 'Parent', busy: !delivered,
      blocks: [
        { id: 'ask', role: 'user', text: 'Start research', startedAt: 1000, turn: { runId: 'first', state: delivered ? 'settled' : 'running' } },
        { id: 'reply', role: 'assistant', text: 'Started the worker.' },
        ...delivered ? [
          { id: 'report', role: 'user' as const, text: raw, agentMessages: [report], startedAt: 2000, turn: { runId: 'report-run', state: 'settled' as const } },
          { id: 'response', role: 'assistant' as const, text: 'I will combine the findings.' },
        ] : [],
      ],
      queuedMessages: [
        // The user's own message whose text merely looks like an envelope stays the user's.
        { id: 'own-first', text: raw, attachments: [] },
        ...delivered ? [] : [{ id: 'incoming', text: raw, agentMessages: [report], attachments: [] }],
        { id: 'own-last', text: 'My follow-up', attachments: [] },
      ],
    },
  });
}
/** A session `parent` started, whose queue holds a follow-up from it and a report from another agent. */
function child(): HostSession {
  return {
    app: 'minicode', projectId: 'project-minicode', revision: 1, createdAt: 0, updatedAt: 0, status: 'running', runId: 'child-run',
    session: {
      id: 'child', cwd: CWD, harness: 'claude', model: 'claude:opus-5-5', modelSettings: {}, runtimeMode: 'supervised', title: 'Worker', busy: true, parentSessionId: 'session-rich',
      blocks: [{ id: 'task', role: 'user', text: 'Research', startedAt: 1000, turn: { runId: 'child-run', state: 'running' } }],
      queuedMessages: [{ id: 'follow', text: 'raw', agentMessages: [{ version: 1, kind: 'message', from: 'session-rich', to: 'child', body: 'Also check the docs.' }], attachments: [] }],
    },
  };
}
const transcript = () => within(screen.getByTestId('transcript'));
const composer = () => within(screen.getByTestId('composer-band'));

test('agent packets use the same left-aligned row through deferred, queued and accepted delivery', async () => {
  const packets: AgentMessage[] = [
    { version: 1, kind: 'message', coordination: 'finding', from: 'agent-token-fixer', to: 'agent-parent', deliveryId: 'finding', body: 'The refresh race is fixed.' },
    { version: 1, kind: 'message', coordination: 'question', from: 'agent-docs-updater', to: 'agent-parent', deliveryId: 'question', body: 'Can I retry the check?' },
  ];
  const state = (stage: 'deferred' | 'queued' | 'starting' | 'accepted'): HostSession => {
    const value = parent(true);
    const accepting = stage === 'starting' || stage === 'accepted';
    const record = stage === 'starting' ? { turn: { runId: 'finding-run', state: 'running' as const } } : { acceptedAt: 3000 };
    const session = {
      ...value.session, id: 'agent-parent', busy: false, pendingAgentMessages: packets,
      queuedMessages: stage === 'deferred' ? [] : [{ id: 'queued-packets', text: 'raw', agentMessages: packets }],
    };
    if (accepting) session.blocks = [
      ...session.blocks!,
      { id: 'accepted-finding', role: 'user', text: 'raw', agentMessages: [packets[0]!], ...record },
      ...stage === 'accepted' ? [{ id: 'accepted-question', role: 'user' as const, text: 'raw', agentMessages: [packets[1]!, packets[0]!], acceptedAt: 3500 }] : [],
    ];
    return { ...value, projectId: 'project-atlas', session };
  };
  const world = await launchChat({ 'agent-parent': () => state('deferred') }, { scenario: 'agents' });
  await world.openChat('agent-parent', 'project-atlas');
  expect(transcript().getByRole('button', { name: 'Token fixer, Done' })).toBeOnTheScreen();
  expect(transcript().getByTestId('user-turn-column')).toHaveStyle({ alignSelf: 'flex-end' });
  const rows = packets.map(packet => transcript().getByTestId(`agent-message:${packet.deliveryId}`));
  const names = ['Token fixer', 'Docs updater'];
  for (const [at, packet] of packets.entries()) {
    const row = rows[at]!;
    expect(row).toHaveStyle({ alignSelf: 'flex-start', alignItems: 'flex-start' });
    expect(within(row).getByRole('button', { name: `Message from ${names[at]}` })).toBeOnTheScreen();
    expect(within(row).getByText(packet.body)).toBeOnTheScreen();
    expect(within(row).getByTestId('incoming-bubble')).toHaveStyle({ borderStyle: 'dashed' });
  }
  expect(transcript().queryByRole('button', { name: 'Discard' })).toBeNull();
  for (const [step, stage] of (['queued', 'starting', 'accepted'] as const).entries()) {
    const next = state(stage);
    const { blocks = [], ...session } = next.session;
    await act(async () => world.deliver({ kind: 'delta', base: next.revision + step, value: { ...next, revision: 3 + step, session },
      blocks, blockIds: blocks.map(block => block.id) }, String(2 + step), 'agent-parent'));
    await settle(world.scheduler);
    for (const [at, packet] of packets.entries()) {
      const row = transcript().getByTestId(`agent-message:${packet.deliveryId}`);
      expect(row).toBe(rows[at]);
      expect(transcript().getAllByText(packet.body)).toHaveLength(1);
      expect(StyleSheet.flatten(within(row).getByTestId('incoming-bubble').props.style).borderStyle).toBe(stage === 'accepted' ? undefined : 'dashed');
    }
  }
});

test.each(['acknowledged', 'refused'] as const)('a turn-less agent steer stays outlined until %s', async outcome => {
  const packet: AgentMessage = { version: 1, kind: 'message', from: 'session-rich', to: 'child', coordination: 'finding',
    deliveryId: 'steer-packet', body: 'The build is ready.' };
  const value = child();
  const { blocks = [], ...session } = value.session;
  const steer = { id: 'steer-block', role: 'user' as const, text: '<minicode>raw</minicode>', agentMessages: [packet] };
  const world = await launchChat({ child: () => ({ ...value, session: { ...session, blocks, queuedMessages: [], pendingAgentMessages: [packet] } }) });
  await world.openChat('child');
  const row = transcript().getByTestId('agent-message:steer-packet');
  const expectRow = (pending: boolean) => {
    expect(transcript().getByTestId('agent-message:steer-packet')).toBe(row);
    expect(transcript().getAllByText(packet.body)).toHaveLength(1);
    expect(StyleSheet.flatten(within(row).getByTestId('incoming-bubble').props.style).borderStyle).toBe(pending ? 'dashed' : undefined);
  };
  let revision = value.revision;
  const publish = async (changed: Block[], order: string[], fields: Partial<HostSession['session']> = {}, runId = value.runId) => {
    const base = revision++;
    await act(async () => world.deliver({ kind: 'delta', base, value: {
      ...value, revision, runId, status: runId ? 'running' : 'idle',
      session: { ...session, queuedMessages: [], ...fields },
    }, blocks: changed, blockIds: order }, String(revision)));
    await settle(world.scheduler);
  };
  const order = [...blocks.map(block => block.id), steer.id];
  const dispatched = { ...steer, dispatchedAt: 2000 };
  await publish([dispatched], order);
  expectRow(true);
  if (outcome === 'acknowledged') {
    await publish([{ ...dispatched, acceptedAt: 3000 }], order);
    expectRow(false);
    return;
  }
  await publish([steer], order);
  expectRow(true);
  await publish([{ id: 'task', role: 'user', text: 'Research', startedAt: 1000, turn: { runId: 'child-run', state: 'stopped' } }],
    blocks.map(block => block.id), { busy: false, queueStatus: 'paused', queuedMessages: [{ id: steer.id, text: steer.text, agentMessages: [packet] }] }, null);
  expectRow(true);
  expect(within(transcript().getByTestId('turn:user:queue:steer-block:0')).getByRole('button', { name: 'Discard' })).toBeOnTheScreen();
  await publish([{ ...steer, startedAt: 4000, turn: { runId: 'retry', state: 'running', acceptedAt: 5000 } }], order, { queueStatus: 'active' }, 'retry');
  expectRow(false);
  expect(transcript().queryByRole('button', { name: 'Discard' })).toBeNull();
});

test('uncertain context stays outlined while untracked legacy steers remain readable', async () => {
  const value = child();
  const { blocks = [], ...session } = value.session;
  const legacy: AgentMessage = { version: 1, kind: 'message', from: 'session-rich', to: 'child', body: 'Check the old fixtures.' };
  const uncertain: AgentMessage = { ...legacy, coordination: 'finding', deliveryId: 'uncertain-context', body: 'The fixture is ready.' };
  const world = await launchChat({ child: () => ({ ...value, session: { ...session, blocks, queuedMessages: [], pendingAgentMessages: [uncertain] } }) });
  await world.openChat('child');
  const row = transcript().getByTestId('agent-message:uncertain-context');
  const context: Block = { id: 'child-run:context', role: 'user', text: 'raw', dispatchedAt: 2000,
    actor: { kind: 'agent', sessionId: 'session-rich' }, agentMessages: [uncertain] };
  const old: Block[] = [
    { id: 'old-one', role: 'user', text: 'raw', agentMessages: [legacy] },
    { id: 'old-two', role: 'user', text: 'raw', agentMessages: [legacy] },
  ];
  await act(async () => world.deliver({ kind: 'delta', base: value.revision, value: {
    ...value, revision: value.revision + 1, session: { ...session, queuedMessages: [] },
  }, blocks: [context, ...old], blockIds: [...blocks, context, ...old].map(block => block.id) }, '2'));
  await settle(world.scheduler);
  expect(transcript().getByTestId('agent-message:uncertain-context')).toBe(row);
  expect(within(row).getByTestId('incoming-bubble')).toHaveStyle({ borderStyle: 'dashed' });
  expect(transcript().getAllByText(uncertain.body)).toHaveLength(1);
  const steers = within(transcript().getByTestId('turn:user:old-one'));
  expect(steers.getByText('2 updates')).toBeOnTheScreen();
  expect(StyleSheet.flatten(steers.getByTestId('incoming-bubble').props.style).borderStyle).toBeUndefined();
  await fireEvent.press(steers.getByRole('button', { name: legacy.body }));
  await fireEvent.press(steers.getByRole('button', { name: '1 earlier' }));
  expect(steers.getAllByText(legacy.body)).toHaveLength(2);
});

test('a chat with only a deferred packet renders it and opens its unlisted sender by session id', async () => {
  const receiver = () => {
    const value = child();
    return { ...value, status: 'idle' as const, session: {
      ...value.session, busy: false, blocks: [], queuedMessages: [], queueStatus: 'paused' as const,
      pendingAgentMessages: [{ version: 1, kind: 'message' as const, coordination: 'finding' as const, from: 'unlisted', to: 'child', deliveryId: 'alone', body: 'Ready to review.' }],
    } };
  };
  const world = await launchChat({ child: receiver, unlisted: () => ({ ...parent(true), session: { ...parent(true).session, id: 'unlisted' } }) });
  await world.openChat('child');
  const row = within(transcript().getByTestId('agent-message:alone'));
  expect(row.getByText('Ready to review.')).toBeOnTheScreen();
  expect(screen.queryByText('No messages')).toBeNull();
  expect(transcript().queryByRole('button', { name: /Discard|Resume/ })).toBeNull();
  await fireEvent.press(row.getByRole('button', { name: 'Message from another session' }));
  await settle(world.scheduler);
  expect(navigationRef.getCurrentRoute()?.params).toMatchObject({ sessionId: 'unlisted', projectId: undefined });
  expect(transcript().getByText('Start research')).toBeOnTheScreen();
});

test('agent sender pills open the other direction and focus a chat already in the stack', async () => {
  const packets = (from: string, to: string, direction: 'up' | 'down'): AgentMessage[] => direction === 'up'
    ? [{ version: 1, kind: 'message', from, to, coordination: 'question', deliveryId: 'up', body: 'Can I rerun the tests?' }]
    : [
      { version: 1, kind: 'message', from, to, coordination: 'answer', deliveryId: 'answer', body: 'Yes, use the test machine.' },
      { version: 1, kind: 'task', from, to, coordination: 'followup', deliveryId: 'task', body: 'Check the fixtures too.' },
    ];
  const fixture = (id: string, messages: AgentMessage[]): HostSession => {
    const value = parent(true);
    return { ...value, projectId: 'project-atlas', session: { ...value.session, id, queuedMessages: [], blocks: [
      { id: 'packet-block', role: 'user', text: 'raw', agentMessages: messages },
    ] } };
  };
  const up = packets('agent-token-fixer', 'agent-parent', 'up');
  const down = packets('agent-parent', 'agent-token-fixer', 'down');
  const world = await launchChat({
    'agent-parent': () => fixture('agent-parent', up),
    'agent-token-fixer': () => fixture('agent-token-fixer', down),
  }, { scenario: 'agents' });
  await world.openChat('agent-parent', 'project-atlas');
  const parentKey = navigationRef.getCurrentRoute()?.key;
  const upward = transcript().getByTestId('agent-message:up');
  const style = StyleSheet.flatten(upward.props.style);
  expect(upward).toHaveStyle({ alignSelf: 'flex-start', alignItems: 'flex-start' });
  await fireEvent.press(within(upward).getByRole('button', { name: 'Message from Token fixer' }));
  await settle(world.scheduler);
  expect(navigationRef.getCurrentRoute()?.params).toMatchObject({ sessionId: 'agent-token-fixer' });
  const downward = transcript().getByTestId('agent-message:answer');
  expect(StyleSheet.flatten(downward.props.style)).toEqual(style);
  expect(within(downward).getByText('2 updates')).toBeOnTheScreen();
  expect(within(downward).getByText(down[1]!.body)).toBeOnTheScreen();
  await fireEvent.press(within(transcript().getByTestId('agent-message:answer')).getByRole('button', { name: 'Message from Harden token refresh' }));
  await settle(world.scheduler);
  expect(navigationRef.getCurrentRoute()?.key).toBe(parentKey);
  expect(navigationRef.getRootState()?.routes.map(route => route.name)).toEqual(['Home', 'Chat']);
});

// D237 queued reports, desktop D6. Defects: an incoming report shows among the user's own queued
// lines over the composer, without its sender; offers the user Steer, Remove or Edit over it;
// loses its body; a text or role heuristic takes the user's envelope-like message for an agent's;
// or the delivered report vanishes, gains a bubble, or merges its reply into the earlier turn.
test('an incoming report is a one-line bubble that opens to its markdown, before and after delivery', async () => {
  let delivered = false;
  const world = await launchChat({ parent: () => parent(delivered) });
  await world.openChat('parent');
  expect(transcript().getByText('Not read yet')).toBeOnTheScreen();
  expect(transcript().getByRole('button', { name: 'Message from Polish the session sidebar, Done' })).toHaveAccessibilityValue({ text: 'Queued for next turn' });
  const line = transcript().getByRole('button', { name: 'Research is ready.' });
  expect(within(line).getByTestId('incoming-bubble')).toHaveStyle({ borderStyle: 'dashed' });
  expect(transcript().queryByText(/^Done$|^Queued/)).toBeNull();
  expect(transcript().queryByText(/Queued · \d of \d/)).not.toBeOnTheScreen();
  expect(transcript().queryByRole('button', { name: /^Steer/ })).not.toBeOnTheScreen();
  expect(transcript().queryByRole('button', { name: /, actions$/ })).not.toBeOnTheScreen();
  expect(composer().queryByText(report.body)).not.toBeOnTheScreen();
  expect(composer().getByText(raw)).toBeOnTheScreen();
  expect(composer().getByText('My follow-up')).toBeOnTheScreen();
  expect(composer().getByRole('button', { name: 'My follow-up, actions' })).toBeOnTheScreen();

  await fireEvent.press(line);
  await settle(world.scheduler);
  expect(transcript().getByText('The sidebar keeps its width.')).toBeOnTheScreen();
  expect(transcript().getByText('ready')).toBeOnTheScreen();
  expect(transcript().queryByText(/\*\*/)).not.toBeOnTheScreen();
  await fireEvent.press(transcript().getByRole('button', { name: 'Show less' }));
  await presentSheets(); await settle(world.scheduler);
  expect(transcript().queryByText('The sidebar keeps its width.')).toBeNull();
  expect(screen.queryByRole('button', { name: 'Remove' })).not.toBeOnTheScreen();
  expect(world.called('sessions.queue.steer')).toEqual([]);
  expect(world.called('sessions.queue.remove')).toEqual([]);

  delivered = true;
  await act(async () => { world.resnapshot(parent(true), '2'); });
  await settle(world.scheduler, 2000);
  expect(transcript().queryByText('Not read yet')).toBeNull();
  const turn = within(screen.getByTestId('turn:user:report'));
  const shown = turn.getByRole('button', { name: 'Research is ready.' });
  expect(StyleSheet.flatten(within(shown).getByTestId('incoming-bubble').props.style).borderStyle).toBeUndefined();
  expect(transcript().queryByText(/<minicode/)).not.toBeOnTheScreen();
  expect(within(screen.getByTestId('turn:agent:report')).getByText('I will combine the findings.')).toBeOnTheScreen();
  const ids = screen.getAllByTestId(/^turn:/).map(item => item.props.testID);
  expect(ids.slice(ids.indexOf('turn:user:report'))).toEqual(['turn:user:report', 'turn:agent:report']);
  await fireEvent.press(shown);
  expect(turn.getByText('ready')).toBeOnTheScreen();
  expect(composer().getByText('My follow-up')).toBeOnTheScreen();
});

test('a report reads under its sender\'s shown title, without the stored harness or its model and effort', async () => {
  const world = await launchChat({ parent: () => parent(true) });
  const rich = (await world.source.call('sessions.list', { projectId: 'project-minicode' })).find(row => row.id === 'session-rich')!;
  await act(async () => { await world.source.call('sessions.update', { projectId: rich.projectId, sessionId: 'session-rich', title: 'claude · Polish the session sidebar (Opus High)' }); });
  await world.openChat('parent');
  await settle(world.scheduler, 2000);
  expect(transcript().getByRole('button', { name: 'Message from Polish the session sidebar, Done' })).toBeOnTheScreen();
  expect(transcript().queryByText(/claude · |Opus High/)).not.toBeOnTheScreen();
});

// Desktop D6 on a paused queue. Defects: a queue holding only incoming reports hides its pause and
// Resume, or a queue with both kinds says it is paused twice.
test("an agent-only paused queue resumes from the transcript; with the user's messages too it says so once", async () => {
  // The user interrupted the turn, which pauses what waits behind it.
  const paused = (id: string, own: boolean) => (value: HostSession): HostSession => ({ ...value, status: 'idle', session: { ...value.session, id, busy: false, queueStatus: 'paused',
    blocks: [{ id: 'ask', role: 'user', text: 'Start research', startedAt: 1000, turn: { runId: 'first', state: 'stopped' } }],
    queuedMessages: value.session.queuedMessages!.filter(item => own || item.agentMessages?.length) } });
  const world = await launchChat({ alone: () => parent(false, paused('alone', false)), both: () => parent(false, paused('both', true)),
    child: () => { const value = parent(false, paused('child', false)); return { ...value, session: { ...value.session, parentSessionId: 'session-rich' } }; } });
  await world.openChat('alone');
  expect(transcript().getByText('Queue paused')).toBeOnTheScreen();
  expect(transcript().queryByText('Not read yet')).toBeNull();
  await fireEvent.press(transcript().getByRole('button', { name: 'Resume the queue' }));
  await settle(world.scheduler);
  expect(world.called('sessions.queue.resume').map(call => call.params)).toEqual([{ sessionId: 'alone' }]);
  await world.openChat('both');
  expect(screen.getAllByText('Queue paused')).toHaveLength(1);
  expect(composer().getByText('Queue paused')).toBeOnTheScreen();
  expect(transcript().getByText('Not read yet')).toBeOnTheScreen();
  await world.openChat('child');
  await fireEvent.press(transcript().getByRole('button', { name: 'Resume the queue' }));
  await settle(world.scheduler);
  expect(world.called('sessions.queue.resume').map(call => call.params)).toEqual([{ sessionId: 'alone' }, { sessionId: 'child' }]);
});

// A child's composer does not take ownership of another session's queued message.
test("a child's chat shows its parent's queued message from its sender, without controls", async () => {
  const world = await launchChat({ child });
  await world.openChat('child');
  expect(transcript().getByRole('button', { name: 'Message from Polish the session sidebar' })).toBeOnTheScreen();
  expect(transcript().getByText('Also check the docs.')).toBeOnTheScreen();
  expect(transcript().getByTestId('incoming-bubble')).toHaveStyle({ borderStyle: 'dashed' });
  expect(transcript().queryByText('Queued')).toBeNull();
  expect(transcript().queryByRole('button', { name: 'Discard' })).not.toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: /^Steer/ })).not.toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: /, actions$/ })).not.toBeOnTheScreen();
  expect(screen.getByLabelText('Message')).toBeOnTheScreen();
});

// Plan task 3.1. Defects: a run reads under the session it fired into or as the user's message, or its waiting message offers controls.
test("an automation's delivered and queued runs read under its stamped name, without controls", async () => {
  const automation = { id: 'daily', name: 'Morning brief' };
  const message = { version: 1, kind: 'message' as const, from: 'child', to: 'child', origin: { kind: 'automation' as const, automationId: 'daily' }, automation };
  const routine = (): HostSession => {
    const value = child();
    value.session.blocks = [{ id: 'run', role: 'user', actor: message.origin, text: '<minicode kind="automation">raw</minicode>', agentMessages: [{ ...message, body: 'Summarize my day' }], startedAt: 1000, turn: { runId: 'child-run', state: 'running' } }];
    value.session.queuedMessages = [{ id: 'next', text: 'raw', followUp: 'queue', agentMessages: [{ ...message, body: 'Check the build' }], attachments: [] }];
    return value;
  };
  const world = await launchChat({ child: routine });
  await world.openChat('child');
  expect(transcript().getAllByLabelText('Message from Morning brief')).toHaveLength(2);
  expect(transcript().getByText('Summarize my day')).toBeOnTheScreen();
  expect(transcript().getByText('Check the build')).toBeOnTheScreen();
  expect(transcript().queryByText(/minicode kind/)).not.toBeOnTheScreen();
  expect(transcript().queryByLabelText('Message from Worker')).not.toBeOnTheScreen();
  expect(transcript().queryByRole('button', { name: 'Discard' })).not.toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: /^Steer/ })).not.toBeOnTheScreen();
});

// Owner ruling 2026-10-23: agent messages always steer. Defects: the parent's message or a report
// on its way into the child's running turn shows tagged Queued, as if it waited for the turn to end.
test("another session's steer into the running turn shows as steered, not queued", async () => {
  const report: AgentMessage = { version: 1, kind: 'outcome', status: 'settled', from: 'session-rich', to: 'child', body: 'The docs match.' };
  const steering = (): HostSession => {
    const value = child();
    return { ...value, session: { ...value.session, queueStatus: 'paused', queuedMessages: [
      { ...value.session.queuedMessages![0]!, followUp: 'steer' },
      { id: 'report', text: 'raw', agentMessages: [report], followUp: 'steer', attachments: [] },
    ] } };
  };
  const world = await launchChat({ child: steering });
  await world.openChat('child');
  const sender = () => transcript().getByRole('button', { name: 'Message from Polish the session sidebar, Done' });
  expect(sender()).toHaveAccessibilityValue({ text: 'Awaiting acceptance' });
  expect(transcript().getByText('2 updates')).toBeOnTheScreen();
  expect(transcript().getByRole('button', { name: 'The docs match.' })).toBeOnTheScreen();
  expect(transcript().queryByText('Queued')).not.toBeOnTheScreen();
  expect(transcript().queryByText('Queue paused')).not.toBeOnTheScreen();
  // Left over once the turn ended, they wait for the paused queue like any other.
  const value = steering();
  await act(async () => world.resnapshot({ ...value, revision: 2, status: 'idle', runId: null, session: { ...value.session, busy: false } }, '2', 'child'));
  await settle(world.scheduler);
  expect(transcript().getByText('Queue paused')).toBeOnTheScreen();
  expect(transcript().getByTestId('incoming-bubble')).toHaveStyle({ borderStyle: 'dashed' });
  expect(sender()).toHaveAccessibilityValue({ text: 'Paused' });
});

// Backend D282, D214, D298. Defects: another session's message whose delivery is uncertain offers
// the user no way out, so the paused queue stays paused for good, or the pause over it offers a
// Resume the machine refuses; one still waiting in the paused queue has no Discard.
test("another session's message whose delivery is uncertain or that waits in a paused queue offers Discard, and no Resume past an uncertain one", async () => {
  const uncertain = (): HostSession => {
    const value = child();
    return { ...value, status: 'idle', runId: null, session: { ...value.session, busy: false, parentSessionId: undefined, queueStatus: 'paused', uncertainQueueIds: ['follow'], queuedMessages: [
      { ...value.session.queuedMessages![0]!, followUp: 'steer' },
      { id: 'task', text: 'raw', agentMessages: [{ version: 1, kind: 'task', from: 'session-rich', to: 'child', body: 'Then the tests.' }], followUp: 'queue', attachments: [] },
    ] } };
  };
  const world = await launchChat({ child: uncertain });
  await world.openChat('child');
  expect(transcript().getByText('Queue paused: discard the uncertain message to resume')).toBeOnTheScreen();
  expect(transcript().queryByRole('button', { name: 'Resume the queue' })).not.toBeOnTheScreen();
  expect(transcript().getAllByText('Delivery uncertain')).toHaveLength(1);
  const discards = transcript().getAllByRole('button', { name: 'Discard' });
  expect(discards).toHaveLength(2);
  expect(within(transcript().getByTestId('turn:user:queue:follow:0')).getByText('Delivery uncertain')).toBeOnTheScreen();
  expect(within(transcript().getByTestId('turn:user:queue:task:0')).queryByText('Delivery uncertain')).toBeNull();
  await act(async () => { fireEvent.press(discards[0]!); });
  await act(async () => { fireEvent.press(discards[1]!); });
  await settle(world.scheduler);
  expect(world.called('sessions.queue.remove').map(call => call.params)).toEqual([{ sessionId: 'child', queueId: 'follow' }, { sessionId: 'child', queueId: 'task' }]);
});

/** Where `element` comes in the transcript's reading order. */
function place(element: ReturnType<typeof screen.getByTestId>): number {
  let at = 0, found = -1;
  const walk = (node: ReturnType<typeof screen.getByTestId>) => {
    if (node === element) found = at;
    at++;
    for (const child of node.children) if (typeof child !== 'string') walk(child);
  };
  walk(screen.getByTestId('transcript'));
  return found;
}
const QUESTION: PendingQuestion = { requestId: 'undo', title: 'Undo safety', questions: [{ id: 'mode', header: 'Undo safety', prompt: 'In place or isolated worktrees?', allowCustom: true, multiSelect: false,
  options: [{ id: 'place', label: 'In place' }, { id: 'trees', label: 'Isolated worktrees' }] }] };
const waitsOn = (request: 'question' | 'approval') => (value: HostSession): HostSession => ({ ...value, session: { ...value.session,
  ...request === 'question' ? { pendingQuestion: QUESTION } : {},
  blocks: [...value.session.blocks!, ...request === 'question' ? [] : [{ id: 'run', role: 'approval' as const, requestId: 'run-tests', text: 'pnpm test' }]] } });

test('a root shell approval draws the literal command, not just its inferred label', async () => {
  const command = "find /work -name '*.md' -delete";
  const world = await launchChat({ parent: () => parent(false, value => ({ ...value, session: { ...value.session, blocks: [...value.session.blocks ?? [], { id: 'literal', role: 'tool', title: 'Find *.md', preview: { kind: 'shell', command }, approval: { requestId: 'literal' } }] } })) });
  await world.openChat('parent');
  expect(transcript().getByText(command)).toBeOnTheScreen();
});

// Owner report 2026-10-23: a question the agent asks stays last, right above the composer, until it
// is answered. Defect: the turn's open question or approval renders inside its turn, so a report
// that arrives for the waiting session lands under it and the card scrolls out of reach.
test.each(['question', 'approval'] as const)('an open %s renders after a report that arrives behind it', async request => {
  const world = await launchChat({ parent: () => parent(false, waitsOn(request)) });
  await world.openChat('parent');
  const card = transcript().getByLabelText(request === 'question' ? 'Question' : 'Approval');
  const report = transcript().getByRole('button', { name: 'Research is ready.' });
  expect(place(transcript().getByText('Started the worker.'))).toBeLessThan(place(report));
  expect(place(report)).toBeLessThan(place(card));
});

// Review L1, the rule the desktop shares (core `runningTurnStart`). Defect: an approval an older
// turn left undecided pins under the running turn, though no decision can reach it any more.
test('an approval an older turn left undecided keeps its place in that turn', async () => {
  const stale = (value: HostSession): HostSession => ({ ...value, session: { ...value.session, blocks: [
    { id: 'old', role: 'user', text: 'Run the old checks', startedAt: 500, turn: { runId: 'old', state: 'interrupted' } },
    { id: 'stale', role: 'approval', requestId: 'stale', text: 'pnpm check' },
    ...value.session.blocks!,
  ] } });
  const world = await launchChat({ parent: () => parent(false, stale) });
  await world.openChat('parent');
  const card = within(screen.getByTestId('turn:agent:old')).getByLabelText('Approval');
  expect(place(card)).toBeLessThan(place(transcript().getByRole('button', { name: 'Research is ready.' })));
  expect(transcript().getAllByLabelText('Approval')).toHaveLength(1);
});

test('discard from an open sheet cannot overwrite a draft restored while it was open', async () => {
  const held = (): HostSession => {
    const value = child();
    return { ...value, status: 'idle', runId: null, session: { ...value.session, busy: false, parentSessionId: undefined, queueStatus: 'paused',
      uncertainQueueIds: ['lost'], queuedMessages: [{ id: 'lost', text: 'My lost steer', attachments: [] }] } };
  };
  const world = await launchChat({ child: held });
  await world.openChat('child');
  await fireEvent.press(composer().getByRole('button', { name: 'My lost steer, actions' }));
  await presentSheets();
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Recovered text');
  await fireEvent.press(screen.getByRole('button', { name: 'Discard: My lost steer' }));
  await presentSheets();
  await settle(world.scheduler);
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('Recovered text');
  expect(world.called('sessions.queue.remove')).toHaveLength(0);
});

async function discardLost(label: string) {
  await fireEvent.press(composer().getByRole('button', { name: 'My lost steer, actions' }));
  await presentSheets();
  expect(screen.getByText('Delivery uncertain')).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Steer' })).not.toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Edit' })).not.toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: `${label}: My lost steer` }));
  await presentSheets();
}

test.each(['own-lost', 'agent-lost'] as const)("with %s uncertain, the composer's queue offers only Discard on it and nothing offers Resume", async lost => {
  const held = (): HostSession => {
    const value = child();
    return { ...value, status: 'idle', runId: null, session: { ...value.session, busy: false, parentSessionId: undefined, queueStatus: 'paused', queuePause: 'stopped', uncertainQueueIds: [lost], queuedMessages: [
      { id: 'own-lost', text: 'My lost steer', followUp: 'steer', attachments: [] },
      { id: 'agent-lost', text: 'raw', agentMessages: [{ version: 1, kind: 'message', from: 'session-rich', to: 'child', body: 'Also check the docs.' }], followUp: 'steer', attachments: [] },
      { id: 'own-ok', text: 'My follow-up', attachments: [] },
    ] } };
  };
  const world = await launchChat({ child: held });
  await world.openChat('child');
  expect(composer().getByText('Queue paused: discard the uncertain message to resume')).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Resume the queue' })).not.toBeOnTheScreen();
  expect(composer().queryByText('Delivery uncertain')).not.toBeOnTheScreen();
  expect(composer().getByRole('button', { name: 'My follow-up, actions' })).toBeOnTheScreen();
  if (lost === 'own-lost') {
    await discardLost('Discard');
  } else {
    await act(async () => { fireEvent.press(transcript().getByRole('button', { name: 'Discard' })); });
  }
  await settle(world.scheduler);
  expect(world.called('sessions.queue.remove').map(call => call.params)).toEqual([{ sessionId: 'child', queueId: lost }]);
});

// Correction 3, N2. Defects: discarding the user's own uncertain message throws its text away, so
// it can't be sent again; or it overwrites what the user is typing.
test.each(['', 'Typing here'])("discarding the user's own uncertain message with %j typed gives its text back", async typed => {
  const held = (): HostSession => {
    const value = child();
    return { ...value, status: 'idle', runId: null, session: { ...value.session, busy: false, parentSessionId: undefined, queueStatus: 'paused', uncertainQueueIds: ['own-lost'], queuedMessages: [
      { id: 'own-lost', text: 'My lost steer', followUp: 'steer', attachments: [] },
    ] } };
  };
  jest.mocked(Clipboard.setStringAsync).mockClear();
  const world = await launchChat({ child: held });
  await world.openChat('child');
  if (typed) await fireEvent.changeText(screen.getByLabelText('Message'), typed);
  await discardLost(typed ? 'Copy and discard' : 'Discard');
  await settle(world.scheduler);
  expect(world.called('sessions.queue.remove').map(call => call.params)).toEqual([{ sessionId: 'child', queueId: 'own-lost' }]);
  expect(screen.getByLabelText('Message').props.value).toBe(typed || 'My lost steer');
  if (typed) expect(Clipboard.setStringAsync).toHaveBeenCalledWith('My lost steer');
  else expect(Clipboard.setStringAsync).not.toHaveBeenCalled();
});

// Correction 4. Defects: Discard brings back the text but loses the attachments; or, while the user
// types, it drops them without saying so first.
test.each(['', 'Typing here'])("discarding the user's own uncertain message with %j typed keeps its attachments or says first that they go", async typed => {
  const held = (): HostSession => {
    const value = child();
    return { ...value, status: 'idle', runId: null, session: { ...value.session, busy: false, parentSessionId: undefined, queueStatus: 'paused', uncertainQueueIds: ['own-lost'], queuedMessages: [
      { id: 'own-lost', text: 'My lost steer', followUp: 'steer', attachments: [{ blobId: 'fake-blob', name: 'notes.txt', mimeType: 'text/plain', kind: 'file', size: 4 }] },
    ] } };
  };
  jest.mocked(Clipboard.setStringAsync).mockClear();
  const world = await launchChat({ child: held });
  await world.openChat('child');
  if (typed) await fireEvent.changeText(screen.getByLabelText('Message'), typed);
  await discardLost(typed ? 'Copy text, drop 1 attachment' : 'Discard');
  await settle(world.scheduler);
  expect(world.called('sessions.queue.remove').map(call => call.params)).toEqual([{ sessionId: 'child', queueId: 'own-lost' }]);
  expect(screen.getByLabelText('Message').props.value).toBe(typed || 'My lost steer');
  if (typed) {
    expect(Clipboard.setStringAsync).toHaveBeenCalledWith('My lost steer');
    expect(screen.queryByRole('button', { name: 'Remove notes.txt' })).toBeNull();
  } else expect(screen.getByRole('button', { name: 'Remove notes.txt' })).toBeTruthy();
});

const waits = (id: string) => within(transcript().getByTestId(id)).getByLabelText(/^Message from /).props.accessibilityValue?.text;

test('pending agent packets carry their exact state under one heading and clear once accepted', async () => {
  const passive: AgentMessage = {
    version: 1, kind: 'notice', coordination: 'finding', policy: 'passive',
    from: 'agent-token-fixer', to: 'agent-parent', deliveryId: 'passive-1', body: 'Passive report.',
  };
  const queuedPassive: AgentMessage = {
    version: 1, kind: 'notice', coordination: 'finding', policy: 'passive',
    from: 'queued-passive-sender', to: 'agent-parent', deliveryId: 'passive-queued-1', body: 'Queued passive report.',
  };
  const queuedNext: AgentMessage = {
    version: 1, kind: 'message', coordination: 'finding',
    from: 'queued-sender', to: 'agent-parent', deliveryId: 'queued-1', body: 'Queued for later.',
  };
  const steering: AgentMessage = {
    version: 1, kind: 'message', coordination: 'finding',
    from: 'steering-sender', to: 'agent-parent', deliveryId: 'steer-1', body: 'Steering now.',
  };
  const pausedMsg: AgentMessage = {
    version: 1, kind: 'message', coordination: 'finding',
    from: 'paused-sender', to: 'agent-parent', deliveryId: 'paused-1', body: 'Paused report.',
  };
  const base = parent(false);
  const runningState: HostSession = {
    ...base,
    projectId: 'project-atlas',
    session: {
      ...base.session,
      id: 'agent-parent',
      busy: true,
      queueStatus: 'active',
      queuedMessages: [
        { id: 'q-next', text: 'raw', followUp: 'queue', agentMessages: [queuedNext] },
        { id: 'q-passive', text: 'raw', followUp: 'queue', agentMessages: [queuedPassive] },
        { id: 'q-steer', text: 'raw', followUp: 'steer', agentMessages: [steering] },
      ],
      pendingAgentMessages: [passive],
    },
  };
  const world = await launchChat({ 'agent-parent': () => runningState }, { scenario: 'agents' });
  await world.openChat('agent-parent', 'project-atlas');

  expect(transcript().getAllByText('Not read yet')).toHaveLength(1);
  expect(transcript().queryByText(/next turn|Awaiting/)).toBeNull();
  expect(waits('agent-message:passive-1')).toBe('Passive · next turn');
  expect(waits('agent-message:passive-queued-1')).toBe('Passive · next turn');
  expect(waits('agent-message:queued-1')).toBe('Queued for next turn');
  expect(waits('agent-message:steer-1')).toBe('Awaiting acceptance');

  const pausedState: HostSession = {
    ...runningState,
    revision: 2,
    status: 'idle',
    runId: null,
    session: {
      ...runningState.session,
      busy: false,
      queueStatus: 'paused',
      queuedMessages: [{ id: 'q-paused', text: 'raw', followUp: 'queue', agentMessages: [pausedMsg] }],
      pendingAgentMessages: [passive],
    },
  };
  await act(async () => { world.resnapshot(pausedState, '2'); });
  await settle(world.scheduler);

  expect(waits('agent-message:paused-1')).toBe('Paused');
  expect(waits('agent-message:passive-1')).toBe('Passive · next turn');

  const acceptedState: HostSession = {
    ...pausedState,
    revision: 3,
    session: {
      ...pausedState.session,
      queueStatus: 'active',
      queuedMessages: [],
      pendingAgentMessages: [],
      blocks: [
        ...pausedState.session.blocks!,
        { id: 'accepted-passive', role: 'user', text: 'raw', acceptedAt: 5000, agentMessages: [passive] },
      ],
    },
  };
  await act(async () => { world.resnapshot(acceptedState, '3'); });
  await settle(world.scheduler);

  const acceptedRow = transcript().getByTestId('agent-message:passive-1');
  expect(waits('agent-message:passive-1')).toBeUndefined();
  expect(acceptedRow).toBeOnTheScreen();
  expect(transcript().queryByText('Not read yet')).toBeNull();
});

test('an unacknowledged block yields to a queued uncertain copy and to a later accepted duplicate', async () => {
  const finding: AgentMessage = {
    version: 1, kind: 'notice', coordination: 'finding',
    from: 'agent-token-fixer', to: 'agent-parent', deliveryId: 'dup-delivery', body: 'Duplicate delivery check.',
  };
  const base = parent(false);
  const uncertainState: HostSession = {
    ...base,
    projectId: 'project-atlas',
    status: 'idle',
    runId: null,
    session: {
      ...base.session,
      id: 'agent-parent',
      busy: false,
      queueStatus: 'paused',
      uncertainQueueIds: ['q-uncertain'],
      blocks: [
        ...base.session.blocks!,
        { id: 'unacked-block', role: 'user', text: 'raw', dispatchedAt: 1500, agentMessages: [finding] },
      ],
      queuedMessages: [
        { id: 'q-uncertain', text: 'raw', agentMessages: [finding] },
      ],
      pendingAgentMessages: [finding],
    },
  };
  const world = await launchChat({ 'agent-parent': () => uncertainState }, { scenario: 'agents' });
  await world.openChat('agent-parent', 'project-atlas');

  expect(transcript().getAllByText('Duplicate delivery check.')).toHaveLength(1);
  const row = transcript().getByTestId('agent-message:dup-delivery');
  expect(within(row).getByText('Delivery uncertain')).toBeOnTheScreen();
  expect(transcript().getAllByText('Delivery uncertain')).toHaveLength(1);
  expect(transcript().getByRole('button', { name: 'Discard' })).toBeOnTheScreen();

  const acceptedState: HostSession = {
    ...uncertainState,
    revision: 2,
    session: {
      ...uncertainState.session,
      blocks: [
        ...uncertainState.session.blocks!,
        { id: 'accepted-block', role: 'user', text: 'raw', acceptedAt: 2500, agentMessages: [finding] },
      ],
    },
  };
  await act(async () => { world.resnapshot(acceptedState, '2'); });
  await settle(world.scheduler);

  expect(transcript().getAllByText('Duplicate delivery check.')).toHaveLength(1);
  const acceptedRow = transcript().getByTestId('agent-message:dup-delivery');
  expect(StyleSheet.flatten(within(acceptedRow).getByTestId('incoming-bubble').props.style).borderStyle).toBeUndefined();
  expect(within(acceptedRow).queryByTestId('pending-agent-status')).toBeNull();
  expect(transcript().queryByRole('button', { name: 'Discard' })).toBeNull();
});

test('terminal unknown passive reports show Delivery uncertain and turn settlement invalidates awaiting cache', async () => {
  const passiveFinding: AgentMessage = {
    version: 1, kind: 'notice', coordination: 'finding', policy: 'passive',
    from: 'agent-token-fixer', to: 'agent-parent', deliveryId: 'passive-unknown', body: 'Passive finding on unknown admission.',
  };
  const liveSteer: AgentMessage = {
    version: 1, kind: 'message', coordination: 'finding',
    from: 'agent-token-fixer', to: 'agent-parent', deliveryId: 'steer-settled-unacked', body: 'Steer whose host turn later settled.',
  };
  const base = parent(false);
  const runningState: HostSession = {
    ...base,
    projectId: 'project-atlas',
    status: 'running',
    runId: 'first',
    session: {
      ...base.session,
      id: 'agent-parent',
      busy: true,
      queuedMessages: [],
      pendingAgentMessages: [],
      blocks: [
        { id: 'ask', role: 'user', text: 'Start research', startedAt: 1000, turn: { runId: 'first', state: 'running', dispatchedAt: 1000, acceptedAt: 1000 } },
        { id: 'steer-live', role: 'user', text: 'raw', dispatchedAt: 1500, actor: { kind: 'agent', sessionId: 'agent-token-fixer' }, agentMessages: [liveSteer] },
      ],
    },
  };
  const world = await launchChat({ 'agent-parent': () => runningState }, { scenario: 'agents' });
  await world.openChat('agent-parent', 'project-atlas');

  expect(waits('agent-message:steer-settled-unacked')).toBe('Awaiting acceptance');
  expect(transcript().getByText('Not read yet')).toBeOnTheScreen();

  const settledUnknownState: HostSession = {
    ...runningState,
    revision: 2,
    status: 'idle',
    runId: null,
    session: {
      ...runningState.session,
      busy: false,
      blocks: [
        { id: 'ask', role: 'user', text: 'Start research', startedAt: 1000, turn: { runId: 'first', state: 'failed', error: 'unknown admission', dispatchedAt: 1000 } },
        { id: 'first:context', role: 'user', text: 'raw', dispatchedAt: 1200, actor: { kind: 'agent', sessionId: 'agent-token-fixer' }, agentMessages: [passiveFinding] },
        runningState.session.blocks![1]!,
      ],
    },
  };
  await act(async () => { world.resnapshot(settledUnknownState, '2'); });
  await settle(world.scheduler);

  const passiveRow = transcript().getByTestId('agent-message:passive-unknown');
  expect(within(passiveRow).getByText('Delivery uncertain')).toBeOnTheScreen();
  expect(within(passiveRow).queryByText('Awaiting acceptance')).toBeNull();
  expect(within(passiveRow).getByTestId('incoming-bubble')).toHaveStyle({ borderStyle: 'dashed' });

  const steerRow = transcript().getByTestId('agent-message:steer-settled-unacked');
  expect(within(steerRow).getByText('Delivery uncertain')).toBeOnTheScreen();
  expect(within(steerRow).queryByText('Awaiting acceptance')).toBeNull();
});
