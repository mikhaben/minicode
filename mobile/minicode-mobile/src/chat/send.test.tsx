import 'expo';
import '../app/runtime';
import { AccessibilityInfo, AppState, ScrollView } from 'react-native';
import { act, fireEvent, screen, within } from '@testing-library/react-native';
import { HostError, type HostDataSource } from '@minicode/host';
import { isKnownBlock, type HostSession, type SessionSync } from '@minicode/protocol';
import { WORK_HOLD_MS } from '@minicode/core';
import { disposeMachineData } from '../data/sourceData';
import { loadPrefsSync, updatePrefs } from '../data/prefs';
import { swipeBack } from '../testing/navigation';
import { launchChat, type ChatWorld } from '../testing/chatWorld';
import { presentSheets, settle, showWholeTranscript } from '../testing/home';
import { DEMO, shownDraft } from '../testing/chat';
import { retained } from '../app/types';
import { sessionState } from '../data/sessionStore';
import { closeSheet } from '../sheets/sheetContext';
import { crafted } from './chat.fixture';

// Mounts of each user turn's view, by turn id: a remount when the echo replaces the sent turn
// would count it twice.
const mockMounts: string[] = [];
jest.mock('./UserTurn', () => {
  const actual = jest.requireActual<typeof import('./UserTurn')>('./UserTurn');
  const React = jest.requireActual<typeof import('react')>('react');
  return { ...actual, UserTurn: (props: Parameters<typeof actual.UserTurn>[0]) => {
    const id = props.turn.id;
    React.useEffect(() => { mockMounts.push(id); }, [id]);
    return React.createElement(actual.UserTurn, props);
  } };
});

const mockedCurrentState = Object.getOwnPropertyDescriptor(AppState, 'currentState')!;
beforeEach(() => {
  jest.useFakeTimers(); loadPrefsSync(); updatePrefs({ undoSend: false }); mockMounts.length = 0;
  Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true, writable: true });
});
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); jest.restoreAllMocks(); Object.defineProperty(AppState, 'currentState', mockedCurrentState); });

/** The chat of the demo's idle session 3, with every `sessions.send` held until the test lets it through or refuses it. */
async function heldSends() {
  const world = await launchChat();
  const gate: { release: () => void; refuse: (error: Error) => void; attempts: { commandId?: string }[] } = { release: () => {}, refuse: () => {}, attempts: [] };
  const original = world.source.call;
  world.source.call = ((method, params, options) => method !== 'sessions.send' ? original(method, params, options)
    : new Promise((resolve, reject) => {
      gate.attempts.push({ commandId: options?.commandId });
      gate.release = () => { void original(method, params, options).then(resolve, reject); };
      gate.refuse = reject;
    })) as typeof original;
  await fireEvent.press(screen.getByRole('button', { name: /^Review minicode · 3, / }));
  await settle(world.scheduler);
  await showWholeTranscript();
  return { world, gate };
}
const field = () => screen.getByLabelText('Message');
const userRows = () => screen.queryAllByTestId(/^turn:user:/).map(row => row.props.testID as string);
async function send(text: string) {
  await fireEvent.changeText(field(), text);
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
}
const flush = (world: ChatWorld, ms = 0) => settle(world.scheduler, ms);

test('a held Codex steer waits in the queue while the session switches to Claude', async () => {
  const value = crafted();
  value.session.blocks = [{
    id: 'old', role: 'user', text: 'First', turn: { runId: 'run-2', state: 'running' },
    turnModel: { harness: 'codex', id: 'codex:gpt-5.6', name: 'GPT' },
  }];
  value.session.sending = [{ id: 'held', method: 'steer', until: Date.now() + 5000, text: 'Next in queue' }];
  const world = await launchChat({ crafted: () => value });
  await world.openChat('crafted');
  expect(screen.getByTestId('queue-pending')).toHaveTextContent('Next in queue');
  expect(within(screen.getByTestId('transcript')).queryByText('Next in queue')).toBeNull();
});

test('Antigravity steers a follow-up during its running turn and offers Steer on queued messages', async () => {
  updatePrefs({ undoSend: false, followUp: 'steer' });
  const value = crafted();
  const running: HostSession = { ...value, status: 'running', runId: 'running-agy', session: {
    ...value.session, harness: 'antigravity', busy: true, queuedMessages: [{ id: 'later', text: 'Already queued' }],
  } };
  const world = await launchChat({ crafted: () => running });
  await world.openChat('crafted');
  expect(screen.queryByText('Steer')).not.toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Already queued, actions' }));
  await flush(world);
  expect(screen.getByRole('button', { name: 'Edit' })).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Steer' })).toBeOnTheScreen();
  await act(async () => { closeSheet(); });
  await flush(world);
  await send('Follow-up');
  expect(world.called('sessions.steer').map(call => call.params)).toEqual([
    expect.objectContaining({ sessionId: 'crafted', text: 'Follow-up' }),
  ]);
  expect(world.called('sessions.queue')).toHaveLength(0);
});

test('Antigravity compacts from its session details and from a typed command', async () => {
  const value = crafted();
  const session: HostSession = { ...value, status: 'idle', runId: null, session: {
    ...value.session, harness: 'antigravity', busy: false, context: { used: 5000, window: 200000 },
  } };
  const world = await launchChat({ crafted: () => session });
  await world.openChat('crafted');
  await fireEvent.press(screen.getByRole('button', { name: 'Session details' }));
  await presentSheets();
  await flush(world);
  expect(screen.getByLabelText('Context, 3% · 5K / 200K tokens')).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Compact' })).toBeOnTheScreen();
  await act(async () => { closeSheet(); });
  await flush(world);
  await send('/compact');
  expect(world.called('sessions.compact').map(call => call.params)).toEqual([{ sessionId: 'crafted' }]);
  expect(world.called('sessions.send')).toHaveLength(0);
});

// D109. Defects: the message shows only once the daemon echoes it (an empty gap, or its text in
// both bubble and field), the echo adds a second row or remounts the first, or the field clears
// before the send is accepted.
test('a sent message is its turn at once, the field reads empty, and the echo keeps the same row', async () => {
  const { world, gate } = await heldSends();
  const before = userRows();
  await send('Ship it');
  const rows = userRows();
  expect(rows).toHaveLength(before.length + 1);
  const sent = rows.at(-1)!;
  expect(screen.getByTestId(sent)).toHaveTextContent('Ship it');
  expect(field().props.value).toBe('');
  expect(screen.queryByText('Message pending…')).not.toBeOnTheScreen();
  await act(async () => { gate.release(); });
  await flush(world, 120);
  expect(userRows()).toEqual(rows);
  expect(screen.getAllByText('Ship it')).toHaveLength(1);
  expect(mockMounts.filter(id => `turn:${id}` === sent)).toHaveLength(1);
  expect(field().props.value).toBe('');
});

// D109. Defects: a refused message's row stays, its text is lost, or text typed while it travelled
// replaces it.
test('a refused message leaves the transcript and comes back to the field ahead of what was typed meanwhile', async () => {
  const { world, gate } = await heldSends();
  const before = userRows();
  await send('Ship it');
  expect(userRows()).toHaveLength(before.length + 1);
  await fireEvent.changeText(field(), 'and the docs');
  expect(field().props.value).toBe('and the docs');
  await act(async () => { gate.refuse(new HostError('The session is already running a turn')); });
  await flush(world);
  expect(userRows()).toEqual(before);
  expect(field().props.value).toBe('Ship it\nand the docs');
  expect(screen.getByText('The session is already running a turn')).toBeOnTheScreen();
});

test.each([false, true])('a refused retry of an uncertain direct steer restores both drafts once after reopening: %s', async reopen => {
  updatePrefs({ followUp: 'steer' });
  const world = await launchChat();
  const sessionId = 'session-6';
  await world.source.call('sessions.configure', { sessionId, harness: 'codex', model: 'codex:gpt-5.4', runtimeMode: 'supervised' });
  await world.source.call('sessions.send', { sessionId, text: 'Start a reply' });
  await flush(world, 120);
  await world.openChat(sessionId);
  const original = world.source.call;
  const attempts: (string | undefined)[] = [];
  let loseAnswer = () => {};
  world.source.call = ((method, params, options) => {
    if (method !== 'sessions.steer') return original(method, params, options);
    attempts.push(options?.commandId);
    if (attempts.length > 1) return Promise.reject(new HostError('The turn already finished'));
    return new Promise((_, reject) => { loseAnswer = () => reject(new HostError('Acknowledgment lost', { kind: 'disconnected', uncertain: true })); });
  }) as typeof original;

  await send('  Also test the sidebar\n');
  await fireEvent.changeText(field(), 'New draft');
  expect(field()).toHaveDisplayValue('New draft');
  await act(async () => { loseAnswer(); });
  await flush(world);
  if (reopen) {
    await swipeBack();
    await world.openChat(sessionId);
  }
  expect(field()).toHaveDisplayValue('New draft');
  expect(attempts).toHaveLength(1);
  await fireEvent.press(screen.getByRole('button', { name: 'Retry original command' }));
  await flush(world);
  expect(screen.getByText('The turn already finished')).toBeOnTheScreen();
  expect(field().props.value).toBe('  Also test the sidebar\n\nNew draft');
  expect(attempts).toEqual([expect.any(String), attempts[0]]);
  await flush(world, 1000);
  expect(field().props.value).toBe('  Also test the sidebar\n\nNew draft');
  expect(attempts).toHaveLength(2);
});

// D109, D116. Defects: a steer or queued message gets a turn of its own before the daemon places
// it, or a Steer the machine queues for the harness shows nowhere while it travels.
test('a message into a running turn gets no row of its own while it travels', async () => {
  const { world, gate } = await heldSends();
  await send('Ship it');
  await act(async () => { gate.release(); });
  await flush(world, 120);
  const running = userRows();
  await send('Also run the tests');
  expect(world.called('sessions.steer')).toHaveLength(1);
  expect(userRows()).toEqual(running);
  // The demo session runs on Claude, whose steer waits first in the machine's queue (core `sentPlace`).
  expect(screen.getByTestId('queue-pending')).toHaveTextContent('Also run the tests');
});

// D109 (perf.md §7 entrance). Defects: opening a chat or paging history replays entrances, a new
// message or reply appears without one, or the send's scroll jumps instead of easing.
test('only turns that arrive after the chat opens enter, and the send eases to the end', async () => {
  const { world, gate } = await heldSends();
  const entering = () => screen.queryAllByTestId(/^enter:/).filter(view => view.props.entering).map(view => view.props.testID as string);
  expect(screen.queryAllByTestId(/^enter:/).length).toBeGreaterThan(0);
  expect(entering()).toEqual([]);
  const scroll = jest.spyOn(ScrollView.prototype, 'scrollToEnd').mockImplementation(() => {});
  await send('Ship it');
  const sent = userRows().at(-1)!.replace('turn:', 'enter:');
  const reply = sent.replace('enter:user:', 'enter:agent:');
  expect(entering()).toEqual([sent, reply]);
  const list = screen.getByTestId('transcript');
  await fireEvent(list, 'contentSizeChange', 375, 2000);
  expect(scroll).toHaveBeenLastCalledWith({ animated: true });
  await act(async () => { gate.release(); });
  await flush(world, 120);
  expect(entering()).toEqual([sent, reply]);
  await fireEvent(list, 'momentumScrollEnd', { nativeEvent: { contentOffset: { x: 0, y: 2000 }, contentSize: { width: 375, height: 2000 }, layoutMeasurement: { width: 375, height: 812 } } });
  await fireEvent(list, 'contentSizeChange', 375, 2100);
  expect(scroll).toHaveBeenLastCalledWith({ animated: false });
});

// D109. Defect: entrances play under Reduce Motion.
test('under Reduce Motion a sent message appears in place', async () => {
  jest.spyOn(AccessibilityInfo, 'isReduceMotionEnabled').mockResolvedValue(true);
  const { gate } = await heldSends();
  await send('Ship it');
  expect(userRows().length).toBeGreaterThan(0);
  expect(screen.queryAllByTestId(/^enter:/).filter(view => view.props.entering)).toEqual([]);
  gate.refuse(new HostError('done'));
});

// Parity audit M3 (parent, 2026-10-23), the desktop's composer: `/compact` alone compacts. Defects:
// it goes out as a message (a `/compact` bubble and an ordinary turn, the literal text for Codex and
// OpenCode), waits out the Undo grace, or its text stays in the field.
test.each([false, true])('a submitted /compact compacts the session instead of sending it (undo send: %s)', async undoSend => {
  updatePrefs({ undoSend });
  const { world, gate } = await heldSends();
  await send('  /Compact ');
  await flush(world);
  await act(async () => { jest.advanceTimersByTime(3000); });
  expect(world.called('sessions.compact').map(call => call.params)).toEqual([{ sessionId: 'session-3' }]);
  expect(gate.attempts).toEqual([]);
  expect(field()).toHaveDisplayValue('');
});

// Defect: a refused /compact fails silently, or its text leaves the field.
test('a refused /compact says why and keeps its text', async () => {
  const { world } = await heldSends();
  const original = world.source.call.bind(world.source);
  world.source.call = ((method, params, options) => method === 'sessions.compact'
    ? Promise.reject(new HostError('Nothing to compact yet')) : original(method, params, options)) as typeof original;
  await send('/compact');
  await flush(world);
  expect(screen.getByText('Nothing to compact yet')).toBeOnTheScreen();
  expect(field()).toHaveDisplayValue('/compact');
});

// Parity audit L5 (parent, 2026-10-23), the desktop's held Stop. Defects: Stop is missing or
// disabled until the daemon names the new run, a Stop pressed meanwhile is lost or cancels a run
// that is not the new one, or a refused send leaves it waiting to cancel a later turn.
test('Stop pressed before the new turn has a run id waits for it, then cancels that run once', async () => {
  const { world, gate } = await heldSends();
  await send('Ship it');
  const stop = screen.getByRole('button', { name: 'Stop' });
  expect(stop).toBeEnabled();
  await fireEvent.press(stop);
  expect(world.called('sessions.cancel')).toEqual([]);
  await act(async () => { gate.release(); });
  await flush(world, 120);
  const sent = (retained(sessionState(DEMO, 'session-3'))?.session.blocks ?? []).filter(isKnownBlock).findLast(block => block.role === 'user');
  const runId = sent?.role === 'user' ? sent.turn?.runId : undefined;
  expect(runId).toBeTruthy();
  expect(world.called('sessions.cancel').map(call => call.params)).toEqual([{ sessionId: 'session-3', runId }]);
});

test('a Stop held for a refused send cancels nothing later', async () => {
  const { world, gate } = await heldSends();
  await send('Ship it');
  await fireEvent.press(screen.getByRole('button', { name: 'Stop' }));
  await act(async () => { gate.refuse(new HostError('The session cannot take this turn.')); });
  await flush(world);
  expect(screen.queryByRole('button', { name: 'Stop' })).not.toBeOnTheScreen();
  await send('Next one');
  await act(async () => { gate.release(); });
  await flush(world, 120);
  expect(world.called('sessions.cancel')).toEqual([]);
});

// Parity audit M4 (parent, 2026-10-23), the desktop's slash autocomplete. Defects: "/" at the
// start shows nothing though the placeholder promises commands, the list ignores what follows the
// slash, a "/" inside the text opens it, or a pick leaves the typed word or the list behind.
test('"/" at the start suggests the session\'s commands, and a pick takes the typed word\'s place', async () => {
  const { world } = await heldSends();
  const strip = () => screen.queryByTestId('slash-suggestions');
  await fireEvent(field(), 'focus');
  await fireEvent.changeText(field(), '/');
  await flush(world);
  expect(within(strip()!).getByRole('button', { name: '/compact' })).toBeOnTheScreen();
  expect(within(strip()!).getByRole('button', { name: '/review' })).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Clear' })).not.toBeOnTheScreen();
  await fireEvent.changeText(field(), '/rev');
  expect(within(strip()!).queryByRole('button', { name: '/compact' })).not.toBeOnTheScreen();
  await fireEvent.press(within(strip()!).getByRole('button', { name: '/review' }));
  expect(shownDraft(field())).toBe('/review ');
  expect(strip()).not.toBeOnTheScreen();
  await fireEvent.changeText(field(), 'see /re');
  expect(strip()).not.toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Clear' })).toBeOnTheScreen();
});

// D109, D276. Defects: the message shows only once the daemon echoes it (an empty gap, or its text in
// both bubble and field), the echo adds a second row or remounts the first, or Undo leaves the
// message for the machine to send.
describe('undo send', () => {
  beforeEach(() => { updatePrefs({ undoSend: true }); });

  async function openChat() {
    const world = await launchChat();
    await fireEvent.press(screen.getByRole('button', { name: /^Review minicode · 3, / }));
    await settle(world.scheduler);
    await showWholeTranscript();
    return world;
  }

  // Defect: the held message has no row until the machine's window ends, or its echo adds a second one.
  test('the held message is one row until its echo, and the echo keeps the same row', async () => {
    const world = await openChat();
    const before = userRows();
    await send('  Ship it\n');
    const rows = userRows();
    expect(rows).toHaveLength(before.length + 1);
    expect(screen.getByTestId(rows.at(-1)!)).toHaveTextContent('Ship it');
    expect(field()).toHaveDisplayValue('');
    expect(world.called('sessions.send')[0]?.params).toMatchObject({ text: 'Ship it', undoMs: 2500 });
    await flush(world);
    expect(screen.getByRole('button', { name: 'Undo send' })).toBeEnabled();
    expect(userRows()).toEqual(rows);
    await flush(world, 2500);
    expect(screen.queryByRole('button', { name: 'Undo send' })).not.toBeOnTheScreen();
    expect(userRows()).toEqual(rows);
    expect(mockMounts.filter(turn => `turn:${turn}` === rows.at(-1))).toHaveLength(1);
  });

  test.each(['sessions.send', 'sessions.queue', 'sessions.steer'] as const)('%s takes a text edit delivered before the Send tap even before the field rerenders', async method => {
    updatePrefs({ followUp: method === 'sessions.queue' ? 'queue' : 'steer' });
    const world = await launchChat();
    const sessionId = method === 'sessions.steer' ? 'session-6' : 'session-3';
    if (method === 'sessions.steer') {
      await world.source.call('sessions.configure', { sessionId, harness: 'codex', model: 'codex:gpt-5.4', runtimeMode: 'supervised' });
    }
    if (method !== 'sessions.send') {
      await world.source.call('sessions.send', { sessionId, text: 'Start a reply' });
      await flush(world, 120);
    }
    await world.openChat(sessionId);
    const original = world.source.call;
    let release = () => {};
    world.source.call = ((name, params, options) => name !== method ? original(name, params, options)
      : new Promise((resolve, reject) => { release = () => { void original(name, params, options).then(resolve, reject); }; })) as typeof original;
    const prefix = 'Draft line\n'.repeat(7);
    const partial = `${prefix}Please finish everyt`;
    const complete = `${prefix}Please finish everything`;
    await fireEvent(field(), 'focus');
    await fireEvent.changeText(field(), partial);
    const focusedField = field();
    const sendButton = screen.getByRole('button', { name: 'Send' });
    await act(async () => {
      focusedField.props.onChangeText(complete);
      await fireEvent.press(sendButton);
    });
    const beforeReceipt = field().props.value;
    await act(async () => { release(); });
    await flush(world);
    expect(world.called(method).map(call => call.params)).toEqual([
      expect.objectContaining({ text: complete, undoMs: 2500 }),
    ]);
    expect(beforeReceipt).toBe('');
    expect(field()).toBe(focusedField);
    expect(field()).toHaveDisplayValue('');
    expect(screen.getByRole('button', { name: 'Undo send' })).toBeEnabled();
    await fireEvent.changeText(field(), 'Next draft');
    expect(field()).toHaveDisplayValue('Next draft');
    await fireEvent.press(screen.getByRole('button', { name: 'Undo send' }));
    await flush(world);
    expect(field()).toHaveDisplayValue(complete);
  });

  test('typing into an empty running composer right before tapping the action sends instead of stopping and never double-submits', async () => {
    const world = await openChat();
    await send('First');
    await flush(world, 2600);
    const original = world.source.call;
    let release = () => {};
    world.source.call = ((method, params, options) => method !== 'sessions.steer' ? original(method, params, options)
      : new Promise((resolve, reject) => { release = () => { void original(method, params, options).then(resolve, reject); }; })) as typeof original;
    const focusedField = field();
    const stopButton = screen.getByRole('button', { name: 'Stop' });
    await act(async () => {
      focusedField.props.onChangeText('Steer immediately');
      await fireEvent.press(stopButton);
      await fireEvent.press(stopButton);
    });
    expect(world.called('sessions.cancel')).toEqual([]);
    expect(world.called('sessions.steer').map(call => call.params)).toEqual([
      expect.objectContaining({ text: 'Steer immediately' }),
    ]);
    await act(async () => { release(); });
    await flush(world);
    expect(world.called('sessions.cancel')).toEqual([]);
    expect(world.called('sessions.steer')).toHaveLength(1);
  });

  // Defect: Undo leaves the held message to be sent, or gives back wire-trimmed rather than raw input.
  test('Undo takes the held message back and returns its raw text, and nothing is sent later', async () => {
    const world = await openChat();
    const before = userRows();
    const raw = '  first\nsecond  ';
    await send(raw);
    await flush(world);
    // Defect (owner 2026-10-31): the field refuses typing during the window, or Undo keeps what was typed in it.
    expect(field().props.editable).toBe(true);
    await fireEvent.changeText(field(), 'typed meanwhile');
    expect(field()).toHaveDisplayValue('typed meanwhile');
    await fireEvent.press(screen.getByRole('button', { name: 'Undo send' }));
    await flush(world);
    expect(field()).toHaveDisplayValue(raw);
    expect(field().props.editable).toBe(true);
    expect(userRows()).toEqual(before);
    await flush(world, 3000);
    expect(userRows()).toEqual(before);
    expect(world.called('sessions.undoSend')).toHaveLength(1);
    expect(world.called('sessions.cancel')).toEqual([]);
  });

  test('releasing Undo after expiry does not send a second draft typed during the hold', async () => {
    const world = await openChat();
    await send('First message');
    await flush(world);
    await fireEvent.changeText(field(), 'Second draft');
    expect(field()).toHaveDisplayValue('Second draft');
    const undoButton = screen.getByRole('button', { name: 'Undo send' });
    await fireEvent(undoButton, 'pressIn');
    await flush(world, 2600);
    const sendButton = screen.getByRole('button', { name: 'Send' });
    expect(sendButton).not.toBe(undoButton);
    await fireEvent.press(undoButton);
    await flush(world);
    expect(field()).toHaveDisplayValue('Second draft');
    expect(world.called('sessions.send')).toHaveLength(1);
    expect(world.called('sessions.steer')).toEqual([]);
    expect(world.called('sessions.queue')).toEqual([]);
    expect(world.called('sessions.undoSend')).toEqual([]);
    await fireEvent.press(sendButton);
    await flush(world);
    expect(world.called('sessions.steer').map(call => call.params)).toEqual([
      expect.objectContaining({ text: 'Second draft' }),
    ]);
  });

  /** Lets Home's placement hold (`WORK_HOLD_MS`) pass, so its rows sit where their status puts them. */
  const placed = async () => { await act(async () => { jest.advanceTimersByTime(WORK_HOLD_MS); }); };
  /** Home's rows of the minicode project, in order, as their labels read. */
  const minicodeRows = () => screen.getAllByRole('button').map(row => row.props.accessibilityLabel as string | undefined)
    .filter((label): label is string => !!label && /^Review minicode · \d+, /.test(label));
  /** Holds every `sessions.send` until `release`, so the tap is seen before the machine answers. */
  function holdSends(world: ChatWorld) {
    const original = world.source.call;
    let release = () => {};
    world.source.call = ((method, params, options) => method !== 'sessions.send' ? original(method, params, options)
      : new Promise((resolve, reject) => { release = () => { void original(method, params, options).then(resolve, reject); }; })) as typeof original;
    return { release: () => release(), restore: () => { world.source.call = original; } };
  }

  // Plan D6, D15, D276. Defects: Home reads the session idle until the machine answers, or moves its
  // row between the tap, the machine's receipt and the turn the window lets go.
  test('Home reads the row as Sending… from the tap and keeps its place through admission', async () => {
    const world = await launchChat();
    expect(minicodeRows()).toEqual(['Review minicode · 3, Idle', 'Review minicode · 6, Idle']);
    const sends = holdSends(world);
    await world.openChat('session-6');
    await send('Ship it');
    await swipeBack();
    await placed();
    expect(minicodeRows()).toEqual(['Review minicode · 3, Idle', 'Review minicode · 6, Sending']);
    await act(async () => { sends.release(); });
    await flush(world);
    await placed();
    expect(minicodeRows()).toEqual(['Review minicode · 3, Idle', 'Review minicode · 6, Sending']);
    await flush(world, 2500);
    await placed();
    expect(minicodeRows()).toEqual(['Review minicode · 3, Idle', 'Review minicode · 6, Working']);
  });

  // Plan D6, D15, D276. Defect: after Undo, Home leaves the row sending, or out of the place it had.
  test('Undo puts the Home row back to its status and place before the send', async () => {
    const world = await launchChat();
    const before = minicodeRows();
    await world.openChat('session-6');
    await send('Take it back');
    await flush(world);
    await swipeBack();
    await placed();
    expect(minicodeRows()).toEqual(['Review minicode · 3, Idle', 'Review minicode · 6, Sending']);
    await world.openChat('session-6');
    await fireEvent.press(screen.getByRole('button', { name: 'Undo send' }));
    await flush(world);
    await swipeBack();
    await placed();
    expect(minicodeRows()).toEqual(before);
    await flush(world, 3000);
    await placed();
    expect(minicodeRows()).toEqual(before);
  });

  // Ruling, machine not open: the machine sends on schedule and Undo waits for the connection.
  // Defect: Undo stays pressable while the machine cannot hear it, or stays disabled after it returns.
  test('Undo is disabled while the machine is offline and enabled again once it reconnects', async () => {
    const world = await openChat();
    await send('Hold on');
    await flush(world);
    expect(screen.getByRole('button', { name: 'Undo send' })).toBeEnabled();
    await act(async () => { world.offline(); });
    expect(screen.getByRole('button', { name: 'Undo send' })).toBeDisabled();
    await act(async () => { world.online(); });
    await flush(world);
    expect(screen.getByRole('button', { name: 'Undo send' })).toBeEnabled();
  });

  // L1. Defect: a steer held for a running Codex turn shows as a second bubble or adds a second
  // working line, in its window or once the machine lets it in.
  test('a held steer into a running turn is one bubble and the turn keeps one working line', async () => {
    const world = await launchChat();
    await world.source.call('sessions.configure', { sessionId: 'session-6', harness: 'codex', model: 'codex:gpt-5.4', runtimeMode: 'supervised' });
    await world.source.call('sessions.send', { sessionId: 'session-6', text: 'Start working' });
    await world.openChat('session-6');
    expect(screen.getAllByTestId('work-row')).toHaveLength(1);
    await send('Keep it small');
    expect(world.called('sessions.steer')[0]?.params).toMatchObject({ text: 'Keep it small', undoMs: 2500 });
    expect(screen.getAllByText('Keep it small')).toHaveLength(1);
    await flush(world);
    expect(screen.getByRole('button', { name: 'Undo send' })).toBeEnabled();
    expect(screen.getAllByText('Keep it small')).toHaveLength(1);
    expect(screen.getAllByTestId('work-row')).toHaveLength(1);
    await flush(world, 2500);
    expect(screen.queryByRole('button', { name: 'Undo send' })).not.toBeOnTheScreen();
    expect(screen.getAllByText('Keep it small')).toHaveLength(1);
    expect(screen.getAllByTestId('work-row')).toHaveLength(1);
  });

  // Item 9, D276. Defect: a sync that lists a held message beside its echo, as one whose sending
  // entry leaves a revision after its turn arrives, shows that message twice.
  test('a held message listed beside its echo is one row', async () => {
    const world = await launchChat();
    const original = world.source.subscribe;
    let held: NonNullable<HostSession['session']['sending']> = [];
    const keep = (sync: SessionSync): SessionSync => {
      if (sync.kind !== 'snapshot' && sync.kind !== 'delta') return sync;
      const sending = sync.value.session.sending ?? [];
      const lingering = held.filter(entry => !sending.some(item => item.id === entry.id));
      held = sending.length ? sending : held;
      return lingering.length ? { ...sync, value: { ...sync.value, session: { ...sync.value.session, sending: [...sending, ...lingering] } } } as SessionSync : sync;
    };
    world.source.subscribe = ((topic, params, handlers, options) => topic !== 'session' ? original(topic, params, handlers, options)
      : original(topic, params, { ...handlers, snapshot: (sync, cursor) => handlers.snapshot(keep(sync as SessionSync) as never, cursor), event: (sync, cursor) => handlers.event(keep(sync as SessionSync) as never, cursor) } as typeof handlers, options)) as HostDataSource['subscribe'];
    await world.openChat('session-6');
    await send('Ship it');
    await flush(world);
    const rows = userRows();
    await flush(world, 2500);
    expect(retained(sessionState(DEMO, 'session-6'))!.session.sending?.map(entry => entry.text)).toEqual(['Ship it']);
    expect(screen.getAllByText('Ship it')).toHaveLength(1);
    expect(userRows()).toEqual(rows);
  });

  // D19, D276. Defect: an edit of the last turn the machine holds shows as a second last turn, from
  // the tap or from the machine's hold, beside the turn it edits.
  test('a held edit of the last turn adds no turn, and the turn it edits stands in for it', async () => {
    const world = await launchChat();
    const { sessionId } = await world.source.call('sessions.create', { projectId: 'project-minicode', harness: 'opencode', model: 'opencode:glm-5', runtimeMode: 'full-access', initialMessage: { text: 'Draft the notes' } });
    await flush(world, 360);
    // The mock's turn asks before its edit, whatever the access.
    const runId = (await world.source.call('sessions.list', { projectId: 'project-minicode' })).find(item => item.id === sessionId)!.runId!;
    await world.source.call('sessions.approve', { sessionId, runId, requestId: `${runId}/approval`, decision: 'allow' });
    await flush(world, 600);
    await world.openChat(sessionId);
    const rows = userRows();
    expect(within(screen.getByTestId(rows.at(-1)!)).getByText('Draft the notes')).toBeOnTheScreen();
    await fireEvent(within(screen.getByTestId(rows.at(-1)!)).getByText('Draft the notes'), 'longPress');
    await presentSheets(); await flush(world);
    await fireEvent.press(screen.getByRole('button', { name: 'Edit and resend' }));
    await presentSheets();
    const original = world.source.call;
    let release = () => {};
    world.source.call = ((method, params, options) => method !== 'sessions.editLastTurn' ? original(method, params, options)
      : new Promise((resolve, reject) => { release = () => { void original(method, params, options).then(resolve, reject); }; })) as typeof original;
    await send('Edited ask');
    expect(world.called('sessions.editLastTurn')[0]?.params).toMatchObject({ text: 'Edited ask', undoMs: 2500 });
    expect(userRows()).toEqual(rows);
    expect(screen.queryByText('Edited ask')).not.toBeOnTheScreen();
    await act(async () => { release(); });
    await flush(world);
    expect(retained(sessionState(DEMO, sessionId))!.session.sending?.map(entry => entry.method)).toEqual(['editLastTurn']);
    expect(userRows()).toEqual(rows);
    expect(screen.queryByText('Edited ask')).not.toBeOnTheScreen();
    expect(within(screen.getByTestId(rows.at(-1)!)).getByText('Draft the notes')).toBeOnTheScreen();
    expect(screen.getByRole('button', { name: 'Undo send' })).toBeEnabled();
  });

  // Ruling 3. Defects: a message another device holds shows twice or not at all, offers Undo here,
  // locks this phone's field, or takes this phone's draft.
  test("another device's held message is one bubble without Undo, and the field stays this phone's", async () => {
    const world = await launchChat();
    const { commandId } = await world.source.call('sessions.send', { sessionId: 'session-6', text: 'Sent from the Mac', undoMs: 2500 });
    await world.openChat('session-6');
    expect(screen.getAllByText('Sent from the Mac')).toHaveLength(1);
    expect(screen.queryByRole('button', { name: 'Undo send' })).not.toBeOnTheScreen();
    await fireEvent.changeText(field(), 'Mine');
    expect(field()).toHaveDisplayValue('Mine');
    await flush(world, 3000);
    expect(screen.getAllByTestId(`turn:user:${commandId}`)).toHaveLength(1);
    expect(world.called('sessions.undoSend')).toEqual([]);
  });

  // Item 7, D276. Defects: a message sent to an idle session that the machine would now queue behind a
  // turn started in its window stays a bubble beside its queue line, or shows twice at admission.
  test('a held message the machine would queue is only its queue line, and one row at admission', async () => {
    const world = await launchChat();
    await world.openChat('session-6');
    await send('Ship it');
    await flush(world);
    const bubble = userRows().find(row => within(screen.getByTestId(row)).queryByText('Ship it'));
    expect(bubble).toBeDefined();
    await world.source.call('sessions.send', { sessionId: 'session-6', text: 'Another device starts a turn' });
    await flush(world);
    const inBubbles = () => userRows().filter(row => within(screen.getByTestId(row)).queryByText('Ship it'));
    expect(inBubbles()).toEqual([]);
    expect(within(screen.getByTestId('queue')).getAllByText('Ship it')).toHaveLength(1);
    // The mock's turn takes a steer at once, so admission puts it in the transcript.
    await flush(world, 2500);
    expect(screen.getAllByText('Ship it')).toHaveLength(1);
    expect(inBubbles()).toEqual([bubble]);
  });

  // Ruling 4. Defects: a message the machine refused at its window's end shows no reason, comes back
  // or leaves the machine before anyone chose, or Edit overwrites what was typed since.
  test('a message the machine refuses shows Not sent with its reason until Edit adds it before what was typed', async () => {
    const world = await launchChat();
    const original = world.source.subscribe;
    const refused = { code: 'unavailable' as const, message: 'The model is unavailable', retryable: false, uncertain: false };
    const mark = (sync: SessionSync): SessionSync => sync.kind !== 'snapshot' && sync.kind !== 'delta' ? sync
      : { ...sync, value: { ...sync.value, session: { ...sync.value.session, sending: sync.value.session.sending?.map(entry => ({ ...entry, refused })) } } } as SessionSync;
    world.source.subscribe = ((topic, params, handlers, options) => topic !== 'session' ? original(topic, params, handlers, options)
      : original(topic, params, { ...handlers, snapshot: (sync, cursor) => handlers.snapshot(mark(sync as SessionSync) as never, cursor), event: (sync, cursor) => handlers.event(mark(sync as SessionSync) as never, cursor) } as typeof handlers, options)) as HostDataSource['subscribe'];
    const call = world.source.call, sent: (string | undefined)[] = [];
    world.source.call = ((method, params, options) => { if (method === 'sessions.send') sent.push(options?.commandId); return call(method, params, options); }) as typeof call;
    await world.openChat('session-6');
    await send('Ship it');
    await flush(world);
    expect(screen.getByLabelText('Not sent')).toBeOnTheScreen();
    expect(screen.getByText('The model is unavailable')).toBeOnTheScreen();
    expect(screen.queryByRole('button', { name: 'Undo send' })).not.toBeOnTheScreen();
    expect(world.called('sessions.undoSend')).toEqual([]);
    await fireEvent.changeText(field(), 'Typed after');
    await fireEvent.press(screen.getByRole('button', { name: 'Edit' }));
    await flush(world);
    expect(world.called('sessions.undoSend').map(entry => entry.params)).toEqual([{ sessionId: 'session-6', messageId: sent[0] }]);
    expect(field()).toHaveDisplayValue('Ship it\nTyped after');
  });

});
