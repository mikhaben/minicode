import 'expo';
import '../app/runtime';
import { act, fireEvent, screen, within } from '@testing-library/react-native';
import type { AgentMessage, Block, HostSession, QueuedMessage } from '@minicode/protocol';
import { loadPrefsSync } from '../data/prefs';
import { disposeMachineData } from '../data/sourceData';
import { launchChat } from '../testing/chatWorld';
import { settle } from '../testing/home';
import { crafted } from './chat.fixture';

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

const T = new Date(2026, 5, 1, 12).getTime();
const update = (from: string, deliveryId: string, body: string, change: Partial<AgentMessage> = {}): AgentMessage =>
  ({ version: 1, kind: 'message', coordination: 'finding', from, to: 'receiver', deliveryId, body, ...change });
const accepted = (at: number, ...agentMessages: AgentMessage[]): Block =>
  ({ id: `block-${agentMessages[0]!.deliveryId}`, role: 'user', text: 'raw', agentMessages, startedAt: T + at, acceptedAt: T + at });
const ask: Block = { id: 'ask', role: 'user', text: 'Run checks', startedAt: T, turn: { runId: 'first', state: 'settled', acceptedAt: T } };
const receiver = (blocks: Block[], session: Partial<HostSession['session']> = {}): HostSession => {
  const base = crafted();
  return { ...base, status: 'idle', runId: null, session: { ...base.session, id: 'receiver', busy: false, blocks: [ask, ...blocks], queuedMessages: [], ...session } };
};
const entry = (id: string, ...agentMessages: AgentMessage[]): QueuedMessage => ({ id, text: 'raw', followUp: 'queue', agentMessages, attachments: [] });
const feed = () => within(screen.getByTestId('transcript'));
const talk = (id: string) => within(feed().getByTestId(`agent-message:${id}`));
const order = () => feed().getAllByTestId(/^agent-message:/).map(row => row.props.testID.slice('agent-message:'.length));
async function open(value: HostSession) {
  const world = await launchChat({ receiver: () => value });
  await world.openChat('receiver');
  return world;
}

test("one agent's updates share a bubble until the chat shows something else", async () => {
  await open(receiver([
    accepted(1000, update('a', 'a1', 'Started the parser.')),
    accepted(2000, update('b', 'b1', 'The docs build.')),
    accepted(3000, update('a', 'a2', 'The parser works.')),
    { id: 'reply', role: 'assistant', text: 'Merging both.' },
    accepted(4000, update('a', 'a3', 'The parser is merged.')),
  ]));
  expect(order()).toEqual(['a1', 'b1', 'a3']);
  expect(talk('a1').getByText('2 updates')).toBeOnTheScreen();
  expect(feed().queryByText('Started the parser.')).toBeNull();
  await fireEvent.press(talk('a1').getByRole('button', { name: 'The parser works.' }));
  expect(feed().queryByText('Started the parser.')).toBeNull();
  await fireEvent.press(talk('a1').getByRole('button', { name: '1 earlier' }));
  expect(talk('a1').getByText('Started the parser.')).toBeOnTheScreen();
  expect(talk('a1').getByText('The parser works.')).toBeOnTheScreen();
  await fireEvent.press(talk('a1').getByRole('button', { name: 'Show less' }));
  expect(feed().queryByText('Started the parser.')).toBeNull();
});

test('a bare done status keeps its bubble and the updates before it', async () => {
  await open(receiver([
    accepted(1000, update('a', 'a1', 'Started the parser.')),
    accepted(2000, update('a', 'a2', 'Status: DONE')),
  ]));
  await fireEvent.press(talk('a1').getByRole('button', { name: 'Status: DONE' }));
  await fireEvent.press(talk('a1').getByRole('button', { name: '1 earlier' }));
  expect(talk('a1').getByText('Started the parser.')).toBeOnTheScreen();
});

test('a line offers more only when it is cut off', async () => {
  await open(receiver([accepted(1000, update('a', 'a1', 'A line that may not fit the bubble.'))]));
  const line = 'A line that may not fit the bubble.';
  const measured = (lines: number) => fireEvent(talk('a1').getByTestId('agent-brief-measure', { includeHiddenElements: true }), 'textLayout', { nativeEvent: { lines: Array(lines).fill({}) } });
  await measured(1);
  expect(feed().queryByText('more')).toBeNull();
  expect(talk('a1').getByText(line)).toBeOnTheScreen();
  await measured(2);
  expect(talk('a1').getByText('more')).toBeOnTheScreen();
  expect(talk('a1').getByText(line).props.numberOfLines).toBe(1);
  await fireEvent.press(talk('a1').getByRole('button', { name: line }));
  expect(talk('a1').getByText(line).props.numberOfLines).toBeFalsy();
});

test('failed and uncertain agents wait first, and each uncertain one keeps its own Discard', async () => {
  const world = await open(receiver([], { queueStatus: 'paused', uncertainQueueIds: ['lost'], queuedMessages: [
    entry('one', update('a', 'a1', 'Parser done.', { kind: 'outcome', status: 'settled', coordination: undefined })),
    entry('two', update('b', 'b1', 'The build broke.', { kind: 'outcome', status: 'failed', coordination: undefined })),
    entry('lost', update('c', 'c1', 'Docs are ready.')),
    entry('three', update('a', 'a2', 'Parser merged.')),
  ] }));
  expect(order()).toEqual(['c1', 'b1', 'a1']);
  expect(talk('c1').getByText('Delivery uncertain')).toBeOnTheScreen();
  expect(talk('b1').getByText('Failed')).toBeOnTheScreen();
  expect(talk('a1').getByText('Parser merged.')).toBeOnTheScreen();
  await fireEvent.press(talk('c1').getByRole('button', { name: 'Discard' }));
  await settle(world.scheduler);
  expect(world.called('sessions.queue.remove').map(call => call.params)).toEqual([{ sessionId: 'receiver', queueId: 'lost' }]);
  await fireEvent.press(feed().getByRole('button', { name: 'Discard all 3' }));
  await settle(world.scheduler);
  expect(world.called('sessions.queue.remove').slice(1).map(call => call.params)).toEqual(['one', 'two', 'three'].map(queueId => ({ sessionId: 'receiver', queueId })));
});

test('more than five waiting agents fold to four until asked for', async () => {
  const waiting = (count: number) => Array.from({ length: count }, (_, at) => entry(`q${at}`, update(`agent-${at}`, `d${at}`, `Update ${at}`)));
  const world = await open(receiver([], { queuedMessages: waiting(5) }));
  expect(order()).toHaveLength(5);
  await act(async () => world.resnapshot({ ...receiver([], { queuedMessages: waiting(7) }), revision: 2 }, '2', 'receiver'));
  await settle(world.scheduler);
  expect(order()).toEqual(['d0', 'd1', 'd2', 'd3']);
  await fireEvent.press(feed().getByRole('button', { name: '3 more agents' }));
  expect(order()).toHaveLength(7);
  expect(feed().getAllByText('Not read yet')).toHaveLength(1);
});
