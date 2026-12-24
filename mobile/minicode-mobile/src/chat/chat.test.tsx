import 'expo';
import '../app/runtime';
import { AppState, Keyboard, ScrollView, StyleSheet, View } from 'react-native';
import { KeyboardController, KeyboardEvents } from 'react-native-keyboard-controller';
import * as Reanimated from 'react-native-reanimated';
import { act, fireEvent, screen, within } from '@testing-library/react-native';
import * as Clipboard from 'expo-clipboard';
import * as Haptics from 'expo-haptics';
import { formatClock, WORK_HOLD_MS } from '@minicode/core';
import type { HostSession, SignInProgress } from '@minicode/protocol';
import type { SubscriptionHandlers } from '@minicode/host';
import { navigationRef } from '../app/AppNavigator';
import { machineStatus } from '../app/hostRuntime';
import { disposeMachineData } from '../data/sourceData';
import { sessionState } from '../data/sessionStore';
import { loadPrefsSync, updatePrefs } from '../data/prefs';
import { closeSheet } from '../sheets/sheetContext';
import { launchChat } from '../testing/chatWorld';
import { presentSheets, settle, showWholeTranscript } from '../testing/home';
import { presentedSheets } from '@minicode/modals/testing';
import { swipeBack } from '../testing/navigation';
import { composerRows, DEMO } from '../testing/chat';
import { setQueuedEdit } from './queuedEdits';
import { BADGE_ROOM } from './ComposerBadges';
import { CWD, crafted, launch, openCrafted, openRow, runOf, type World } from './chat.fixture';

// Render counts below each memo boundary (perf.md §3): segment leaves, the turn lines (the stand-in
// renders whenever its turn does) and the header (it reads the project's appearance on every render).
const mockRenders = { segments: [] as string[], ticker: 0, header: 0 };
let mockChatFreeze: { value: boolean };
// The composer height the dock space reads on the UI thread; the library mock evaluates an animated
// style only when its component renders, which the memoized transcript does not do on a layout.
let mockComposerHeight: { value: number };
jest.mock('./Transcript', () => {
  const actual = jest.requireActual<typeof import('./Transcript')>('./Transcript');
  const React = jest.requireActual<typeof import('react')>('react');
  return { ...actual, Transcript: (props: Parameters<typeof actual.Transcript>[0]) => {
    mockChatFreeze = props.inputs.freeze;
    mockComposerHeight = props.inputs.composerHeight;
    return React.createElement(actual.Transcript, props);
  } };
});
jest.mock('./markdownNodes', () => {
  const actual = jest.requireActual<typeof import('./markdownNodes')>('./markdownNodes');
  return { ...actual, MarkdownBody: (props: Parameters<typeof actual.MarkdownBody>[0]) => { mockRenders.segments.push(props.segment.source); return actual.MarkdownBody(props); } };
});
jest.mock('./TurnLine', () => {
  const actual = jest.requireActual<typeof import('./TurnLine')>('./TurnLine');
  const React = jest.requireActual<typeof import('react')>('react');
  return { ...actual, TurnLine: (props: Parameters<typeof actual.TurnLine>[0]) => { mockRenders.ticker++; return React.createElement(actual.TurnLine, props); } };
});
jest.mock('../data/appearance', () => {
  const actual = jest.requireActual<typeof import('../data/appearance')>('../data/appearance');
  return { ...actual, useProjectAppearance: (project: Parameters<typeof actual.useProjectAppearance>[0]) => { mockRenders.header++; return actual.useProjectAppearance(project); } };
});
function resetRenders() { mockRenders.segments = []; mockRenders.ticker = 0; mockRenders.header = 0; }

/** Waits out the turn line's hold, so the status that arrived meanwhile ticks in. */
async function hold() { await act(async () => { jest.advanceTimersByTime(WORK_HOLD_MS); }); }

test('shows a badge above the field', async () => {
  const value = crafted();
  value.attributes = { 'module:plugins': { role: 'captain' } };
  value.session.queuedMessages = [{ id: 'badge-queued', text: 'Queued request' }];
  value.session.editingQueuedMessageId = 'badge-queued';
  const world = await launchChat({ crafted: () => value });
  await world.openChat('crafted');
  const expectBadgeAboveField = () => {
    expect(screen.getAllByTestId('composer-badges')).toHaveLength(1);
    const band = screen.getByTestId('composer-badges');
    expect(within(band).getByTestId('composer-badge-role')).toHaveTextContent('captain');
    expect(within(band).queryByRole('button')).toBeNull();
    const tree = JSON.stringify(screen.toJSON());
    expect(tree.indexOf('"testID":"composer-badges"')).toBeLessThan(tree.indexOf('"testID":"composer-field"'));
  };
  expect(screen.getByTestId('composer-field')).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Cancel edit' })).toBeNull();
  expectBadgeAboveField();
  try {
    await act(async () => setQueuedEdit(DEMO, 'crafted', {
      queueId: 'badge-queued', inField: true, original: { text: 'Queued request', files: [] },
      text: 'Queued request', kept: [], saving: false,
      hold: { kind: 'held', connection: machineStatus(DEMO), seen: true },
    }));
    await settle(world.scheduler);
    expect(screen.getByLabelText('Message')).toHaveProp('placeholder', 'Queued message');
    expect(screen.getByRole('button', { name: 'Cancel edit' })).toBeOnTheScreen();
    expectBadgeAboveField();
  } finally {
    await act(async () => setQueuedEdit(DEMO, 'crafted', undefined));
  }
});

test('updates the badge on an attribute-only resnapshot and removes it when cleared', async () => {
  const value = crafted();
  value.attributes = { 'module:plugins': { role: 'captain' } };
  const world = await launchChat({ crafted: () => value });
  await world.openChat('crafted');
  expect(screen.getByTestId('composer-badge-role')).toHaveTextContent('captain');
  await act(async () => world.resnapshot({ ...value, attributes: { 'module:plugins': { role: 'master' } } }, '2'));
  await settle(world.scheduler);
  expect(screen.getByTestId('composer-badge-role')).toHaveTextContent('master');
  await act(async () => world.resnapshot({ ...value, attributes: { 'module:plugins': { 'dt-role': 'master' } } }, '3'));
  await settle(world.scheduler);
  expect(screen.queryByTestId('composer-badge-role')).toBeNull();
  expect(screen.getByTestId('composer-badge-dt-role')).toHaveTextContent('master');
  await act(async () => world.resnapshot({ ...value, attributes: {} }, '4'));
  await settle(world.scheduler);
  expect(screen.queryByTestId('composer-badges')).toBeNull();
});

test('shows three badges and +2 for five', async () => {
  const value = crafted();
  value.attributes = { 'module:plugins': { e: 'fifth', c: 'third', a: 'first', d: 'fourth', b: 'second' } };
  const world = await launchChat({ crafted: () => value });
  await world.openChat('crafted');
  const band = screen.getByTestId('composer-badges');
  expect(within(band).getAllByText(/^(first|second|third)$/).map(node => node.props.children)).toEqual(['first', 'second', 'third']);
  expect(within(band).getByTestId('composer-badge-more')).toHaveTextContent('+2');
  expect(within(band).queryByText('fourth')).toBeNull();
  expect(within(band).queryByText('fifth')).toBeNull();
  await act(async () => world.resnapshot({ ...value, attributes: { 'module:plugins': { a: 'first', b: 'second', c: 'third', d: 'fourth' } } }, '2'));
  await settle(world.scheduler);
  expect(screen.getByTestId('composer-badge-more')).toHaveTextContent('+1');
});

test('a prompt stopped before delivery explains the missing context and Resend preserves its attachments', async () => {
  const world = await launch();
  await world.openChat('crafted');
  const value = crafted();
  value.status = 'idle'; value.session.busy = false;
  const attachments = [{ kind: 'file' as const, name: 'original.txt', mimeType: 'text/plain', size: 4, path: '/synthetic/original.txt' }];
  value.session.blocks = [{ id: 'unsent', role: 'user', text: 'Original request', attachments, startedAt: 1000, durationMs: 1000, turn: { runId: 'unsent', state: 'stopped' } }];
  await act(async () => world.resnapshot(value, '2'));
  await settle(world.scheduler);
  const card = screen.getByLabelText('Message not sent');
  expect(within(card).getByText('The model did not receive this message.')).toBeOnTheScreen();
  await fireEvent.press(within(card).getByRole('button', { name: 'Resend' }));
  await settle(world.scheduler);
  expect(world.called('sessions.send').map(call => call.params)).toEqual([{ sessionId: 'crafted', text: 'Original request', attachments, followUp: 'steer' }]);
});

test('a late reminder cannot open a sheet after the same chat regains focus', async () => {
  const world = await launch();
  await world.openChat('crafted');
  let read!: () => void;
  const reminders = jest.spyOn(world.source, 'call').mockImplementationOnce(() => new Promise(resolve => { read = () => resolve([]); }));
  await fireEvent.press(screen.getByRole('button', { name: 'Session actions' }));
  expect(read).toBeDefined();
  await presentSheets();
  await fireEvent.press(screen.getByRole('button', { name: 'Remind me' }));
  await act(async () => { navigationRef.navigate('Notes'); });
  await swipeBack();
  await act(async () => { read(); });
  await settle(world.scheduler);
  await presentSheets();
  expect(presentedSheets()).toHaveLength(0);
  expect(mockChatFreeze.value).toBe(false);
  reminders.mockRestore();
});

function holdKeyboard() {
  const visible = jest.mocked(KeyboardController.isVisible).mockReturnValue(true);
  const events = jest.mocked(KeyboardEvents.addListener).mockClear();
  return () => {
    visible.mockReturnValue(false);
    for (const [event, listener] of events.mock.calls) if (event === 'keyboardDidHide') listener(KeyboardController.state());
  };
}

test.each(['Access: Supervised', 'Attach', 'Session actions'])('a pending %s does not follow the user away from Chat', async label => {
  const world = await launch();
  await world.openChat('crafted');
  const hidden = holdKeyboard();
  const freeze = mockChatFreeze;
  await fireEvent.press(screen.getByRole('button', { name: label }));
  await swipeBack();
  await act(async () => { hidden(); });
  await presentSheets();
  expect(navigationRef.getCurrentRoute()?.name).toBe('Home');
  expect(presentedSheets()).toHaveLength(0);
  expect(freeze.value).toBe(false);
});
test.each(['blur', 'blur-return', 'session-change'] as const)('a pending picker belongs only to its original focus and session (%s)', async path => {
  const world = await launch();
  await world.openChat('crafted');
  const hidden = holdKeyboard();
  await fireEvent.press(screen.getByRole('button', { name: 'Access: Supervised' }));
  if (path === 'session-change') await world.openChat('session-2');
  else {
    await act(async () => { navigationRef.navigate('Notes'); });
    if (path === 'blur-return') await swipeBack();
  }
  await act(async () => { hidden(); });
  await presentSheets();
  expect(presentedSheets()).toHaveLength(0);
  expect(mockChatFreeze.value).toBe(false);
  if (path === 'blur-return') {
    await fireEvent.press(screen.getByRole('button', { name: 'Access: Supervised' }));
    await presentSheets();
    expect(presentedSheets()).toHaveLength(1);
    expect(mockChatFreeze.value).toBe(true);
    await act(async () => { closeSheet(); });
    expect(mockChatFreeze.value).toBe(false);
  }
});
test.each(['Access: Supervised', 'Attach', 'Session actions', 'Model: Claude Opus 5.5'])('chat presents %s while the keyboard is still dismissing', async label => {
  const dismiss = jest.spyOn(Keyboard, 'dismiss');
  const world = await launch();
  await world.openChat('crafted');
  await fireEvent(screen.getByLabelText('Message'), 'focus', { nativeEvent: {} });
  const hidden = holdKeyboard();
  dismiss.mockClear();
  const freeze = mockChatFreeze;
  const button = screen.getByRole('button', { name: label });
  await fireEvent.press(button);
  await fireEvent.press(button);
  await settle(world.scheduler);
  await presentSheets();
  expect(presentedSheets()).toHaveLength(1);
  expect(dismiss).toHaveBeenCalledTimes(1);
  expect(freeze.value).toBe(false);
  if (label === 'Access: Supervised') {
    world.deliver({ kind: 'delta', base: 1, value: { ...crafted(), revision: 2 }, blocks: [], appends: [{ blockId: 'reply-2', from: 'Para one.\n\nPara two.\n\nGrowing'.length, append: ' beneath Access' }] }, '2');
    await settle(world.scheduler);
    expect(screen.getByText('Growing beneath Access', { includeHiddenElements: true })).toBeOnTheScreen();
    expect(screen.getByRole('radio', { name: 'Supervised', checked: true })).toBeOnTheScreen();
  }
  await act(async () => { hidden(); });
  expect(freeze.value).toBe(true);
  await act(async () => { closeSheet(); });
  expect(freeze.value).toBe(false);
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Draft after closing');
  expect(screen.getByLabelText('Message')).toHaveProp('value', 'Draft after closing');
  dismiss.mockRestore();
});

// React Native's jest setup mocks `currentState` as a function; the 1 Hz clock runs only for 'active'.
const mockedCurrentState = Object.getOwnPropertyDescriptor(AppState, 'currentState')!;
beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); updatePrefs({ undoSend: false }); resetRenders(); Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true, writable: true }); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); Object.defineProperty(AppState, 'currentState', mockedCurrentState); });

// C-MOB-CHAT, D44, D78, D27. Defects: tool or reasoning blocks shown inline, or the reply's Copy
// writing something other than the turn's copy text.
test("agent turns show only their reply, and its footer's Copy writes the turn's copy text", async () => {
  const world = await launch();
  await openRow(world, 'Polish the session sidebar');
  expect(screen.getByText('Polish the session sidebar and explain the changes.')).toBeOnTheScreen();
  for (const hidden of ['First inspect the sidebar, then make a small, focused change.', 'Read src/main.ts', 'Find session rows', 'Shell', 'Review sidebar']) expect(screen.queryByText(hidden)).not.toBeOnTheScreen();
  await fireEvent.press(within(screen.getByTestId('turn-footer')).getByRole('button', { name: 'Copy' }));
  await act(async () => { for (let turn = 0; turn < 4; turn++) await Promise.resolve(); });
  expect(jest.mocked(Clipboard.setStringAsync).mock.calls.at(-1)?.[0]).toMatch(/^Sidebar tasks\n\nThe sidebar keeps[\s\S]*Pinned work stays at the top, and folders preserve your organization\.$/);
  expect(screen.getByRole('alert', { name: 'Copied' })).toBeOnTheScreen();
});

// D10, D78, task 5.1. Defects: the note action saving the wrong block or not toggling, removing
// leaving the remove state, or a note another client saves from this message not flipping it.
test('saving a message as a note shows the remove state, removing restores it, and a note saved elsewhere flips it', async () => {
  const world = await launch();
  await openRow(world, 'Polish the session sidebar');
  const noteAction = async () => {
    await presentSheets(); await settle(world.scheduler);
    return ['Add to notes', 'Remove from notes'].filter(name => within(screen.getByTestId('turn-footer')).queryByRole('button', { name }));
  };
  // The agent turn's note: its last assistant block and the turn's copy text (D78).
  expect(await noteAction()).toEqual(['Add to notes']);
  await fireEvent.press(screen.getByRole('button', { name: 'Add to notes' }));
  await settle(world.scheduler);
  expect(screen.getByRole('alert', { name: 'Saved to notes' })).toBeOnTheScreen();
  expect(await noteAction()).toEqual(['Remove from notes']);
  expect(await world.source.call('notes.list', { sourceSessionId: 'session-rich' })).toEqual([expect.objectContaining({
    sourceSessionId: 'session-rich', sourceBlockId: 'answer', body: expect.stringMatching(/^Sidebar tasks\n\nThe sidebar keeps[\s\S]*preserve your organization\.$/), scope: { kind: 'project', projectId: 'project-minicode' },
  })]);
  await fireEvent.press(screen.getByRole('button', { name: 'Remove from notes' }));
  await settle(world.scheduler);
  expect(screen.getByRole('alert', { name: 'Removed from notes' })).toBeOnTheScreen();
  expect(await world.source.call('notes.list', { sourceSessionId: 'session-rich' })).toEqual([]);
  expect(await noteAction()).toEqual(['Add to notes']);
  await act(async () => { closeSheet(); });
  await act(async () => { await world.source.call('notes.upsert', { note: { id: 'desktop', title: 'From the desktop', body: 'Saved there', sourceSessionId: 'session-rich', sourceBlockId: 'answer' } }); });
  await settle(world.scheduler);
  expect(await noteAction()).toEqual(['Remove from notes']);
  await act(async () => { closeSheet(); });
});

// D63, task 5.1 source row. Defects: a chat opened at a message starting elsewhere or still
// following the end, a gone message without the toast, or a chat without `projectId` that never
// takes it from the session.
test('a chat opened at a message starts there, a gone message shows a toast, and a missing project comes from the session', async () => {
  const world = await launch();
  const scrolls = jest.spyOn(ScrollView.prototype, 'scrollTo').mockImplementation(() => {});
  /** Opens the chat at `blockId` and lays the row with id `turnId` out at `y`, as the device would. */
  async function openAt(blockId: string, turnId: string | undefined, y: number, projectId?: string) {
    scrolls.mockClear();
    await act(async () => { navigationRef.navigate('Chat', { machine: 'mock-local', sessionId: 'crafted', blockId, ...(projectId ? { projectId } : {}) }); });
    // The transcript mounts a frame after the screen, then opens on the message.
    await settle(world.scheduler); await settle(world.scheduler);
    if (turnId) await act(async () => { fireEvent(screen.getByTestId(`turn:${turnId}`), 'layout', { nativeEvent: { layout: { x: 0, y, width: 375, height: 60 } } }); });
  }
  try {
    await openAt('ask-2', 'user:ask-2', 480);
    expect(scrolls.mock.calls).toEqual([[{ y: 480, animated: false }]]);
    expect(screen.getByRole('button', { name: 'Jump to latest' })).toBeOnTheScreen();
    expect(screen.queryByRole('alert', { name: 'That message is gone' })).not.toBeOnTheScreen();
    expect(world.called('sessions.markSeen').map(call => call.params)).toContainEqual({ projectId: 'project-minicode', sessionId: 'crafted' });
    await swipeBack(); await settle(world.scheduler);
    await openAt('reply-1', 'agent:ask-1', 120, 'project-minicode');
    expect(scrolls.mock.calls).toEqual([[{ y: 120, animated: false }]]);
    await swipeBack(); await settle(world.scheduler);
    // A message the live conversation no longer has opens at the latest turn, following (D90).
    await openAt('gone', undefined, 0, 'project-minicode');
    expect(scrolls).not.toHaveBeenCalled();
    expect(screen.getByRole('alert', { name: 'That message is gone' })).toBeOnTheScreen();
    expect(screen.queryByRole('button', { name: 'Jump to latest' })).not.toBeOnTheScreen();
  } finally { scrolls.mockRestore(); }
});

// Perf test 17 at the screen level, D49. Defects: the bubble's image as a data URI, or a reopened
// chat reading the blob again.
test('a sent image shows from the blob file cache, read once across reopening the chat', async () => {
  const world = await launch();
  await openRow(world, 'Polish the session sidebar');
  await settle(world.scheduler);
  const image = screen.getByLabelText('sidebar.png');
  expect(image.props.source.uri).toMatch(/^file:\/\/.*00000000-0000-4000-8000-000000000001$/);
  const reads = world.called('blobs.read').length;
  expect(reads).toBeGreaterThan(0);
  await swipeBack(); await settle(world.scheduler);
  await openRow(world, 'Polish the session sidebar');
  expect(screen.getByLabelText('sidebar.png').props.source.uri).toBe(image.props.source.uri);
  expect(world.called('blobs.read')).toHaveLength(reads);
});

// C-MOB-CHAT, mobile-app D10, D27. Defects: a running turn without its line or status, Allow sent
// for another run, or cards still enabled offline.
test('a running turn shows its orb and status in the working row; offline disables the card and keeps the draft', async () => {
  const world = await launch();
  await openRow(world, 'Review minicode · 3');
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Ship it');
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(world.scheduler, 120);
  const line = () => screen.getAllByTestId('work-row').at(-1)!;
  expect(within(line()).getByTestId('orb', { includeHiddenElements: true })).toBeOnTheScreen();
  expect(within(line()).getByText('Sending…')).toBeOnTheScreen();
  await hold();
  expect(within(line()).getByText('Thinking…')).toBeOnTheScreen();
  await settle(world.scheduler, 120);
  await hold();
  expect(within(line()).getByText('Reading file…')).toBeOnTheScreen();
  await settle(world.scheduler, 120);
  await hold();
  expect(within(line()).getByText('Waiting for approval…')).toBeOnTheScreen();
  const card = screen.getByLabelText('Approval');
  expect(within(card).getByText('Update src/main.ts')).toBeOnTheScreen();
  expect(within(card).getByText('Waiting for you')).toBeOnTheScreen();
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Keep me');
  await act(async () => world.offline());
  expect(within(card).getByRole('button', { name: 'Allow' })).toBeDisabled();
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('Keep me');
  expect(screen.getByLabelText(/^Demo is offline/)).toBeOnTheScreen();
});

test('a finished turn ends with one footer of Copy, the note toggle, Worked for and its finish time; the running turn and messages show none', async () => {
  const world = await launch();
  await openCrafted(world);
  const footers = screen.getAllByTestId('turn-footer');
  expect(footers).toHaveLength(1);
  const footer = within(screen.getByTestId('turn:agent:ask-1')).getByTestId('turn-footer');
  for (const name of ['Copy', 'Add to notes']) expect(within(footer).getByRole('button', { name })).toBeOnTheScreen();
  expect(within(footer).getByText('Worked for 42s')).toBeOnTheScreen();
  expect(within(footer).getByText(formatClock(43000, '24h'))).toBeOnTheScreen();
  expect(within(screen.getByTestId('turn:agent:ask-2')).queryByTestId('turn-footer')).not.toBeOnTheScreen();
  expect(screen.queryAllByText(/^\d{1,2}:\d{2}(\s[AP]M)?$/)).toHaveLength(1);
});

test('the footer Copy shows a check for two seconds and writes the whole turn, not one message', async () => {
  const world = await launch();
  await openCrafted(world);
  const footer = within(screen.getByTestId('turn:agent:ask-1')).getByTestId('turn-footer');
  await fireEvent.press(within(footer).getByRole('button', { name: 'Copy' }));
  await act(async () => { for (let turn = 0; turn < 4; turn++) await Promise.resolve(); });
  expect(jest.mocked(Clipboard.setStringAsync).mock.calls.at(-1)).toEqual(['Old reply one.\n\nOld reply two.']);
  expect(within(footer).getByRole('button', { name: 'Copied' })).toBeOnTheScreen();
  await act(async () => { jest.advanceTimersByTime(2000); });
  expect(within(footer).getByRole('button', { name: 'Copy' })).toBeOnTheScreen();
});

test('a long press on a message opens no menu and its text is natively selectable', async () => {
  const world = await launch();
  await openCrafted(world);
  const impact = jest.mocked(Haptics.impactAsync);
  impact.mockClear();
  for (const text of ['Second ask', 'Old reply two.']) {
    await fireEvent(screen.getByText(text), 'longPress');
    await presentSheets(); await settle(world.scheduler);
    expect(presentedSheets()).toHaveLength(0);
    expect(screen.getByText(text).props.accessibilityActions).toBeUndefined();
  }
  expect(impact).not.toHaveBeenCalled();
  const selectable = (node: ReturnType<typeof screen.getByText> | null): unknown => node && (node.props.selectable ?? selectable(node.parent));
  for (const text of ['Second ask', 'Old reply two.']) expect(selectable(screen.getByText(text))).toBe(true);
});

// Owner, 2026-10-13: a tap on free space puts the keyboard away. Defects: a tap on a message or
// between messages leaving the keyboard up, or the transcript taking a button's first tap to hide
// the keyboard ('never') or never hiding it ('always').
test('a tap on a message or the free space around it hides the keyboard, and buttons keep their taps', async () => {
  const dismiss = jest.spyOn(Keyboard, 'dismiss');
  try {
    const world = await launch();
    await openCrafted(world);
    await fireEvent(screen.getByLabelText('Message'), 'focus', { nativeEvent: {} });
    expect(screen.getByTestId('transcript').props).toMatchObject({ keyboardShouldPersistTaps: 'handled', keyboardDismissMode: 'interactive' });
    await fireEvent.press(screen.getByText('Second ask'));
    expect(dismiss).toHaveBeenCalledTimes(1);
  } finally { dismiss.mockRestore(); }
});

// Owner, 2026-10-13, shot 03: a `/compact` turn rendered as an empty reply with only its icons.
// Defects: a `/compact` bubble, an empty agent turn or an icon row for the compaction, the
// line missing, or an automatic one losing its origin or its reply.
test('a compaction is one quiet line, with no bubble and no actions', async () => {
  const compacted = (): HostSession => {
    const value = crafted();
    const blocks = value.session.blocks!;
    return { ...value, status: 'idle', runId: null, session: { ...value.session, id: 'compacted', busy: false, blocks: [
      blocks[0]!, blocks[1]!,
      { id: 'compact', role: 'user', text: '/compact', turn: { runId: 'run-compact', state: 'settled' }, startedAt: 45000, durationMs: 3000, compaction: { origin: 'user' } },
      { id: 'compact-status', role: 'system', text: 'Compacted context' },
      { id: 'hey', role: 'user', text: 'hey', turn: { runId: 'run-hey', state: 'settled' }, startedAt: 50000, durationMs: 1000 },
      { id: 'hey-reply', role: 'assistant', text: 'Hey! What do you want to test next?' },
      { id: 'auto', role: 'user', text: '/compact', turn: { runId: 'run-auto', state: 'settled' }, startedAt: 60000, durationMs: 3000, compaction: { origin: 'automatic' } },
      { id: 'auto-reply', role: 'assistant', text: 'Kept the plan in context.' },
    ] } };
  };
  const world = await launchChat({ compacted });
  await world.openChat('compacted');
  const row = () => screen.getByTestId('turn:agent:compact');
  expect(within(row()).getByTestId('compaction')).toHaveTextContent('Conversation compacted');
  expect(within(row()).queryAllByRole('button')).toHaveLength(0);
  expect(screen.queryByText('/compact')).not.toBeOnTheScreen();
  expect(screen.queryByTestId('turn:user:compact')).not.toBeOnTheScreen();
  expect(screen.getByText('Hey! What do you want to test next?')).toBeOnTheScreen();
  expect(within(screen.getByTestId('turn:agent:auto')).getByTestId('compaction')).toHaveTextContent('Conversation compacted');
  expect(within(screen.getByTestId('turn:agent:auto')).getByText('Kept the plan in context.')).toBeOnTheScreen();
});

test.each(['user', 'automatic'] as const)('%s compaction shows live status then one divider before the follow-up', async (origin) => {
  const value = crafted();
  const compact = { id: 'compact', role: 'user', text: '/compact', compaction: { origin }, startedAt: 45000 } as const;
  const progress = { id: 'progress', role: 'system', text: 'Compacting context…' } as const;
  const running: HostSession = { ...value, status: 'running', runId: 'run-compact', session: { ...value.session, busy: true, blocks: [
    { ...compact, turn: { runId: 'run-compact', state: 'running' } }, progress,
  ] } };
  const world = await launchChat({ crafted: () => running });
  await world.openChat('crafted');
  expect(screen.queryByTestId('compaction')).toBeNull();
  expect(screen.getByLabelText('Compacting context…')).toBeOnTheScreen();

  const settled: HostSession = { ...running, status: 'idle', runId: null, session: { ...running.session, busy: false, blocks: [
    { ...compact, turn: { runId: 'run-compact', state: 'settled' } }, progress,
    { id: 'after', role: 'user', text: 'Follow-up', turn: { runId: 'run-after', state: 'settled' } },
  ] } };
  await act(async () => world.resnapshot(settled, '2'));
  await settle(world.scheduler);
  expect(screen.getAllByTestId('compaction')).toHaveLength(1);
  expect(screen.getByTestId('compaction')).toHaveTextContent('Conversation compacted');
  expect(screen.queryByLabelText('Compacting context…')).toBeNull();
  const transcript = JSON.stringify(screen.toJSON());
  expect(screen.getByText('Follow-up')).toBeOnTheScreen();
  expect(transcript.indexOf('Conversation compacted')).toBeLessThan(transcript.indexOf('Follow-up'));
});

test('a held Codex steer opens in the queue during compaction', async () => {
  const value = crafted();
  const running: HostSession = { ...value, status: 'running', runId: 'run-compact', session: {
    ...value.session, harness: 'codex', busy: true,
    sending: [{ id: 'held', method: 'steer', until: Date.now() + 5000, text: 'Keep going after compaction' }],
    blocks: [{ id: 'compact', role: 'user', text: '/compact', compaction: { origin: 'user' }, turn: { runId: 'run-compact', state: 'submitted' } }],
  } };
  const world = await launchChat({ crafted: () => running });
  await world.openChat('crafted');
  expect(screen.getByLabelText('Compacting context…')).toBeOnTheScreen();
  expect(screen.getByTestId('queue-pending')).toHaveTextContent('Keep going after compaction');
  expect(within(screen.getByTestId('transcript')).queryByText('Keep going after compaction')).toBeNull();
});

// Owner, 2026-10-13: "merge Copy harness ID and Copy Minicode ID into one, Copy session ID", one
// line to paste into an agent. Defects: two copy rows, the harness part missing once the harness has
// an id or present before it has one, the wrong harness name, or a copy without the Copied toast.
test('the session menu has one Copy session ID that copies both ids on one line', async () => {
  const world = await launch();
  const copied = () => jest.mocked(Clipboard.setStringAsync).mock.calls.at(-1)?.[0];
  const copy = async () => {
    await fireEvent.press(screen.getByRole('button', { name: 'Session actions' }));
    await presentSheets(); await settle(world.scheduler);
    expect(screen.getAllByRole('button', { name: /^Copy .*ID$/i })).toHaveLength(1);
    await fireEvent.press(screen.getByRole('button', { name: 'Copy session ID' }));
    await act(async () => { for (let turn = 0; turn < 4; turn++) await Promise.resolve(); });
    expect(screen.getByRole('alert', { name: 'Copied' })).toBeOnTheScreen();
    await presentSheets();
  };
  await openCrafted(world);
  await copy();
  expect(copied()).toBe('minicode-session-id:crafted');
  await swipeBack(); await settle(world.scheduler);
  await openRow(world, 'Polish the session sidebar');
  await copy();
  expect(copied()).toBe('minicode-session-id:session-rich claude-code-session-id:provider-demo');
});

// Owner, 2026-10-13 (chat open glitch). Defects: the composer's frosted band appears a task after
// the push starts, or the transcript mounts with a dock space sized for no composer and then
// grows, moving the end after the chat has shown.
test("the composer's band and the transcript's dock space are sized before the transcript's first frame", async () => {
  const measure = jest.spyOn(View.prototype, 'measure').mockImplementation(function (this: { props: { testID?: string } }, callback: (x: number, y: number, width: number, height: number) => void) {
    if (this.props.testID === 'composer-band') callback(0, 0, 390, 140);
  } as never);
  try {
    const world = await launch();
    await act(async () => { navigationRef.navigate('Chat', { machine: 'mock-local', sessionId: 'crafted', projectId: 'project-minicode' }); });
    await settle(world.scheduler);
    expect(StyleSheet.flatten(screen.getByTestId('composer-blur', { includeHiddenElements: true }).props.style).height).toBe(140);
    expect(StyleSheet.flatten(screen.getByTestId('transcript-dock-space', { includeHiddenElements: true }).props.style).height).toBe(140 + 17);
  } finally { measure.mockRestore(); }
});

test('a badge floating above the composer gives the last message its own room above the usual gap', async () => {
  const measure = jest.spyOn(View.prototype, 'measure').mockImplementation(function (this: { props: { testID?: string } }, callback: (x: number, y: number, width: number, height: number) => void) {
    if (this.props.testID === 'composer-band') callback(0, 0, 390, 140);
  } as never);
  try {
    const value = crafted();
    value.attributes = { 'module:plugins': { role: 'captain' } };
    const world = await launchChat({ crafted: () => value });
    await act(async () => { navigationRef.navigate('Chat', { machine: 'mock-local', sessionId: 'crafted', projectId: 'project-minicode' }); });
    await settle(world.scheduler);
    expect(screen.getByTestId('composer-badge-role')).toHaveTextContent('captain');
    expect(StyleSheet.flatten(screen.getByTestId('composer-blur', { includeHiddenElements: true }).props.style).height).toBe(140);
    expect(StyleSheet.flatten(screen.getByTestId('transcript-dock-space', { includeHiddenElements: true }).props.style).height).toBe(140 + BADGE_ROOM + 17);
  } finally { measure.mockRestore(); }
});

// Owner, 2026-10-13. Defects: the band reports only its first height, so when the draft opens the
// second row the frosted band and the transcript's dock space stay calm-sized and the last message
// hides behind + and Send; or they keep the taller size once the draft is cleared.
test("the frosted band and the transcript's dock space follow the composer from the calm row to the typing rows and back", async () => {
  const world = await launch();
  await world.openChat('crafted');
  const layout = (height: number) => fireEvent(screen.getByTestId('composer-band'), 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 390, height } } });
  // The frosted band's height, and the composer height the dock space adds its 17 pt to (Transcript.test).
  const sizes = () => [StyleSheet.flatten(screen.getByTestId('composer-blur', { includeHiddenElements: true }).props.style).height, mockComposerHeight.value];
  await layout(140);
  expect(composerRows()).toBe('one row');
  expect(sizes()).toEqual([140, 140]);
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Gener');
  expect(composerRows()).toBe('two rows');
  // The field grows by its 38 pt row of + and Send.
  await layout(178);
  expect(sizes()).toEqual([178, 178]);
  await fireEvent.changeText(screen.getByLabelText('Message'), '');
  expect(composerRows()).toBe('one row');
  await layout(140);
  expect(sizes()).toEqual([140, 140]);
});

// D99 with the coin-runner crash (owner, 2026-10-13), and the open's fade. Defect: the transcript,
// while it fades in, holds or gates the header and composer, so their controls do nothing until it
// shows.
test('while the transcript is still fading in, the header and the composer controls open their sheets', async () => {
  // The fade stays at its start: it never reaches its end in this test.
  const fade = jest.spyOn(Reanimated, 'withTiming').mockImplementation((() => 0) as never);
  try {
    const world = await launch();
    await act(async () => { navigationRef.navigate('Chat', { machine: 'mock-local', sessionId: 'crafted', projectId: 'project-minicode' }); });
    await settle(world.scheduler);
    const faded = () => StyleSheet.flatten(screen.getByTestId('transcript-fade', { includeHiddenElements: true }).props.style).opacity;
    expect(faded()).toBe(0);
    for (const name of ['Model: Claude Opus 5.5', 'Access: Supervised', 'Attach', 'Session details', 'Session actions']) {
      const control = screen.getByRole('button', { name });
      expect(screen.getByTestId('transcript-frame', { includeHiddenElements: true })).not.toContainElement(control);
      await fireEvent.press(control);
      await presentSheets(); await settle(world.scheduler);
      expect(presentedSheets()).toHaveLength(1);
      await act(async () => { closeSheet(); });
      await presentSheets();
    }
    // Owner report 2026-10-29: a reopened chat stayed blank until the keyboard opened. A fade that
    // never ends still shows the transcript by its deadline, three fades long.
    await act(async () => { jest.advanceTimersByTime(600); });
    expect(faded()).toBe(1);
  } finally { fade.mockRestore(); }
});

// Owner, 2026-10-12 and 2026-10-13: monocode's one-line work row. Defects: a time or a decided
// request's line in the feed, a row that does not name the model or follow the state, or a waiting
// request card hidden.
test('a working turn is one row with its orb and state after the latest content, and a waiting request shows its card', async () => {
  const world = await launch();
  await openRow(world, 'Review minicode · 3');
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Ship it');
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(world.scheduler, 120);
  const row = () => screen.getByTestId('work-row');
  const orb = () => within(row()).getByTestId('orb', { includeHiddenElements: true }).props.nativeID;
  expect(within(row()).queryByText('Opus 5.5')).not.toBeOnTheScreen();
  expect(orb()).toBe('orb:rings:sending');
  expect(within(row()).getByText('Sending…')).toBeOnTheScreen();
  await hold();
  expect(orb()).toBe('orb:rings:thinking');
  expect(within(row()).getByText('Thinking…')).toBeOnTheScreen();
  expect(screen.getAllByText('Thinking…')).toHaveLength(1);
  expect(within(row()).queryByText(/^[\d:]+$/)).not.toBeOnTheScreen();
  await settle(world.scheduler, 120);
  await hold();
  expect(within(row()).getByText('Reading file…')).toBeOnTheScreen();
  expect(orb()).toBe('orb:rings:reading');
  await settle(world.scheduler, 120);
  await hold();
  expect(within(row()).getByText('Waiting for approval…')).toBeOnTheScreen();
  expect(orb()).toBe('orb:rings:attention');
  const card = screen.getByLabelText('Approval');
  expect(within(card).getByText('Update src/main.ts')).toBeOnTheScreen();
  expect(screen.getByTestId('work-row')).toBe(screen.getAllByTestId(/^(turn:|work-row)/).at(-1));
  await fireEvent.press(within(card).getByRole('button', { name: 'Allow' }));
  await settle(world.scheduler);
  expect(screen.queryByLabelText('Approval')).not.toBeOnTheScreen();
  expect(screen.queryByText('Allowed')).not.toBeOnTheScreen();
  expect(screen.getAllByTestId('work-row')).toHaveLength(1);
});

test('Allow sends sessions.approve with the current run', async () => {
  const world = await launch();
  await openRow(world, 'Review minicode · 3');
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Ship it');
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(world.scheduler, 360);
  const runId = await runOf(world.source, 'project-minicode', 'session-3');
  await fireEvent.press(screen.getByRole('button', { name: 'Allow' }));
  await settle(world.scheduler);
  expect(world.called('sessions.approve').map(call => call.params)).toEqual([{ sessionId: 'session-3', runId, requestId: `${runId}/approval`, decision: 'allow' }]);
});

// Perf tests 7 and 10 (PC-7, D50). Defects: settled segments, other turns or the header re-render
// on a streamed append; the 1 Hz clock re-rendering a turn.
test('streaming re-renders only the growing segment; the clock re-renders no turn', async () => {
  const world = await launch();
  await openCrafted(world);
  expect(screen.getByText('Para two.')).toBeOnTheScreen();
  expect(screen.getByText('Old reply two.')).toBeOnTheScreen();
  resetRenders();
  let text = 'Para one.\n\nPara two.\n\nGrowing', revision = 1;
  for (let step = 0; step < 10; step++) {
    const append = ` word${step}`;
    world.deliver({ kind: 'delta', base: revision, value: { ...crafted(), revision: revision + 1 }, blocks: [], appends: [{ blockId: 'reply-2', from: text.length, append }] }, String(revision + 1));
    text += append; revision++;
    await settle(world.scheduler, 120);
  }
  expect(screen.getByText(/^Growing word0 .* word9$/)).toBeOnTheScreen();
  expect(mockRenders.segments.length).toBeGreaterThan(0);
  expect(mockRenders.segments.every(source => source.startsWith('Growing'))).toBe(true);
  expect(mockRenders.header).toBe(0);
  resetRenders();
  await act(async () => { jest.advanceTimersByTime(1000); });
  expect(mockRenders).toEqual({ segments: [], ticker: 0, header: 0 });
});

// Perf test 21. Defect: a resync snapshot equal to the known state repaints the transcript.
test('a resync snapshot equal to the known session re-renders no segment', async () => {
  const world = await launch();
  await openCrafted(world);
  resetRenders();
  world.resnapshot(crafted(), '1');
  await settle(world.scheduler);
  expect(mockRenders).toEqual({ segments: [], ticker: 0, header: 0 });
});

// Perf test 11 at the screen level (D46, L1). Defects: Chat subscribing to the full view on a daemon
// that serves the chat view, a closed screen keeping its subscription, or a reopen that waits for
// the daemon instead of painting the cached transcript and resuming from its cursor.
test('Chat holds its chat-view subscription; leaving closes it and reopening paints the cache and resumes with the cursor', async () => {
  const world = await launch();
  const views = () => world.subscribes.filter(entry => entry.topic === 'session').map(entry => (entry.params as { view?: string }).view ?? 'full');
  await openRow(world, 'Review minicode · 3');
  expect(world.open('session')).toBe(1);
  expect(views().at(-1)).toBe('chat');
  await swipeBack();
  await settle(world.scheduler);
  expect(world.open('session')).toBe(0);
  expect(sessionState('mock-local', 'session-3').kind).toBe('ready');
  await fireEvent.press(screen.getByRole('button', { name: /^Review minicode · 3, / }));
  // Layout passes and frames only: no host frame is delivered before the transcript shows. It mounts
  // a frame after the screen, then lays out.
  await act(async () => { jest.advanceTimersByTime(100); });
  await act(async () => { jest.advanceTimersByTime(16); });
  expect(screen.getByText('The focused review is complete.')).toBeOnTheScreen();
  const subscribes = world.subscribes.filter(entry => entry.topic === 'session');
  expect(subscribes[subscribes.length - 1].options?.cursor).toBeDefined();
  expect(world.open('session')).toBe(1);
});

// D18 through the real model sheet. Defect: the chat's model sheet changes nothing, or the send
// goes out before `sessions.configure`.
test('the chat model sheet switches harness and model; the next send configures first', async () => {
  const world = await launch();
  await openRow(world, 'Review minicode · 3');
  await fireEvent.press(screen.getByRole('button', { name: 'Model: Claude Opus 5.5' }));
  await presentSheets(); await settle(world.scheduler);
  await fireEvent.press(screen.getByRole('radio', { name: 'Codex' }));
  await fireEvent.press(screen.getByRole('radio', { name: 'GPT-5.4, codex' }));
  await settle(world.scheduler);
  expect(screen.getByRole('button', { name: 'Model: GPT-5.4' })).toBeOnTheScreen();
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Try Codex');
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(world.scheduler);
  const writes = world.calls.filter(call => call.method === 'sessions.configure' || call.method === 'sessions.send');
  expect(writes.map(call => call.method)).toEqual(['sessions.configure', 'sessions.send']);
  expect(writes[0].params).toMatchObject({ sessionId: 'session-3', harness: 'codex', model: 'codex:gpt-5.4' });
});

// D76 with the owner's rows (2026-10-13). Defects: the title repeated in the sheet, a folder row
// (the header names the project), a session in its project folder without its Git branch (the
// session's own branch names only a worktree's), a worktree without its name and branch, a branch
// row outside a Git repository, cache or token rows without data or from the wrong turn, Compact
// enabled while the session runs, or the account named by its folder instead of its login.
test('the session sheet shows account, machine, branch or worktree, cache and session tokens and context, values only', async () => {
  const HOME = '/Users/demo';
  const served = (id: string, fields: Partial<HostSession['session']>, projectId = 'project-minicode') => (): HostSession => ({
    app: 'minicode', projectId, revision: 1, createdAt: 0, updatedAt: 0, status: 'idle',
    session: { id, cwd: CWD, harness: 'claude', model: 'claude:opus-5-5', modelSettings: {}, runtimeMode: 'supervised', title: `claude · ${id}`, context: { used: 5000, window: 200000 },
      blocks: [{ id: `${id}-ask`, role: 'user', text: 'Hello', turn: { runId: `${id}-run`, state: 'settled' } }, { id: `${id}-reply`, role: 'assistant', text: 'Hi.' }], ...fields },
  });
  const world = await launchChat({
    crafted,
    sidebar: served('sidebar', { cwd: `${HOME}/code/minicode-worktrees/sidebar-polish`, worktreeCwd: `${HOME}/code/minicode-worktrees/sidebar-polish`, branch: 'ui/sidebar-polish' }),
    notes: served('notes', { cwd: `${HOME}/writing/field-notes` }, 'project-notes'),
  });
  // The reset's distance depends on the clock; the limits line is checked as served.
  const rows = () => screen.queryAllByLabelText(/^(Account|Machine|Folder|Worktree|Branch|Last response|Cache|Session|Context|Automation), /)
    .map(row => (row.props.accessibilityLabel as string).replace(/resets in \S+$/, 'resets in …'));
  const sheet = async (sessionId: string, projectId = 'project-minicode') => {
    await world.openChat(sessionId, projectId);
    await fireEvent.press(screen.getByRole('button', { name: 'Session details' }));
    await presentSheets(); await settle(world.scheduler);
  };
  await sheet('crafted');
  expect(rows()).toEqual([
    'Account, Personal, w:18% · resets in …', 'Machine, Demo', 'Branch, main',
    'Cache, 86% · 160.3K read · 10 new', 'Session, 2 turns · 1.8K output · 100% cached',
    'Context, 36% · 71K / 200K tokens', 'Automation, Review recent changes',
  ]);
  expect(world.called('git.branches').map(call => call.params)).toEqual([{ cwd: CWD }]);
  expect(screen.getAllByText('Crafted chat', { includeHiddenElements: true })).toHaveLength(1);
  expect(screen.getByRole('button', { name: 'Compact' })).toBeDisabled();
  await fireEvent.press(screen.getByRole('button', { name: 'Automation, Review recent changes' }));
  await settle(world.scheduler);
  expect(navigationRef.getCurrentRoute()).toMatchObject({ name: 'Automation', params: { id: 'daily-review' } });
  await swipeBack(); await settle(world.scheduler);
  await swipeBack(); await settle(world.scheduler);
  await sheet('sidebar');
  expect(rows()).toEqual(['Account, Personal, w:18% · resets in …', 'Machine, Demo', 'Worktree, sidebar-polish · ui/sidebar-polish', 'Context, 3% · 5K / 200K tokens']);
  await act(async () => { closeSheet(); });
  await swipeBack(); await settle(world.scheduler);
  // A folder outside Git, and a harness that reported no token counts: neither row.
  await sheet('notes', 'project-notes');
  expect(within(screen.getByRole('button', { name: 'Session details' })).getByText('notes')).toBeOnTheScreen();
  expect(screen.queryByText(/^claude · /, { includeHiddenElements: true })).not.toBeOnTheScreen();
  expect(rows()).toEqual(['Account, Personal, w:18% · resets in …', 'Machine, Demo', 'Context, 3% · 5K / 200K tokens']);
  await fireEvent.press(screen.getByRole('button', { name: 'Compact' }));
  await settle(world.scheduler);
  expect(world.called('sessions.compact').map(call => call.params)).toEqual([{ sessionId: 'notes' }]);
});

// D68. Defects: a chat that never marks its session seen on open, on a settle it shows, or on leaving.
test('the chat marks its session seen on open, when a viewed turn settles, and on leaving', async () => {
  const world = await launch();
  await openRow(world, 'Review minicode · 3');
  const seen = () => world.called('sessions.markSeen').length;
  expect(seen()).toBe(1);
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Ship it');
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(world.scheduler, 360);
  expect(seen()).toBe(1);
  await fireEvent.press(screen.getByRole('button', { name: 'Allow' }));
  await settle(world.scheduler, 600);
  expect(seen()).toBe(2);
  await swipeBack(); await settle(world.scheduler);
  expect(seen()).toBe(3);
  expect(world.called('sessions.markSeen').every(call => JSON.stringify(call.params) === JSON.stringify({ projectId: 'project-minicode', sessionId: 'session-3' }))).toBe(true);
});

const sendAndAllow = async (world: World, text: string) => {
  await fireEvent.changeText(screen.getByLabelText('Message'), text);
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(world.scheduler, 360);
  await fireEvent.press(screen.getByRole('button', { name: 'Allow' }));
  await settle(world.scheduler, 600);
};

test('a turn settling while the app is backgrounded is not marked seen', async () => {
  const firstListener = jest.mocked(AppState.addEventListener).mock.calls.length;
  const world = await launch();
  await openCrafted(world);
  const seen = () => world.called('sessions.markSeen').length;
  const listeners = jest.mocked(AppState.addEventListener).mock.calls.slice(firstListener).map(call => call[1]);
  await act(async () => { for (const listener of listeners) listener('background'); });
  const before = seen();
  const settled = crafted();
  settled.status = 'idle'; settled.session.busy = false;
  settled.session.blocks = settled.session.blocks!.map(block => block.role === 'user' && block.id === 'ask-2' ? { ...block, turn: { runId: 'run-2', state: 'settled' } } : block);
  await act(async () => world.resnapshot(settled, '2'));
  await settle(world.scheduler);
  expect(seen()).toBe(before);
  await act(async () => { for (const listener of listeners) listener('active'); });
  expect(seen()).toBe(before + 1);
});

// Task 4.1, D19. Defects: a failed turn without its card, Retry sending something other than the
// turn's message (or as a new command reusing the old one), or Retry enabled offline.
test('a failed turn shows the red card; Retry resends its message, and offline disables Retry', async () => {
  const world = await launch();
  await openRow(world, 'Review minicode · 3');
  await sendAndAllow(world, 'Make it fail');
  const card = screen.getByLabelText('Turn failed');
  expect(within(card).getByText("Claude Code couldn't finish")).toBeOnTheScreen();
  expect(within(card).getByText('Mock turn failed')).toBeOnTheScreen();
  const sent = world.called('sessions.send')[0]!.params as { text: string };
  await fireEvent.press(within(card).getByRole('button', { name: 'Retry' }));
  await settle(world.scheduler);
  expect(world.called('sessions.send').map(call => call.params)).toEqual([{ sessionId: 'session-3', text: 'Make it fail', followUp: 'steer' }, { sessionId: 'session-3', text: sent.text, followUp: 'steer' }]);
  expect(screen.queryByRole('button', { name: 'Retry' })).not.toBeOnTheScreen();
  await settle(world.scheduler, 360);
  await fireEvent.press(screen.getByRole('button', { name: 'Allow' }));
  await settle(world.scheduler, 600);
  // Only the latest failed turn offers Retry.
  expect(screen.getAllByLabelText('Turn failed')).toHaveLength(2);
  expect(screen.getAllByRole('button', { name: 'Retry' })).toHaveLength(1);
  await act(async () => world.offline());
  expect(within(screen.getAllByLabelText('Turn failed')[1]!).getByRole('button', { name: 'Retry' })).toBeDisabled();
});

test('Retry of a failed turn preserves an unsent composer draft with the same text', async () => {
  const world = await launch();
  await openRow(world, 'Review minicode · 3');
  await sendAndAllow(world, 'Make it fail');
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Make it fail');
  await fireEvent.press(screen.getByRole('button', { name: 'Retry' }));
  await settle(world.scheduler);
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('Make it fail');
  expect(world.called('sessions.send').map(call => call.params)).toEqual([
    { sessionId: 'session-3', text: 'Make it fail', followUp: 'steer' }, { sessionId: 'session-3', text: 'Make it fail', followUp: 'steer' },
  ]);
});

test('the rich session shows the usage-limit card and the paused queue with Resume', async () => {
  const world = await launch();
  await openRow(world, 'Polish the session sidebar');
  const limit = screen.getByLabelText('Usage limit');
  expect(within(limit).getByText('Claude Code usage limit')).toBeOnTheScreen();
  expect(within(limit).getByText('Paused')).toBeOnTheScreen();
  // The fixture's window reset on 8 Oct 2026, so the card offers Resume, not the switch (cards.test.tsx covers both).
  expect(within(limit).queryByRole('switch')).toBeNull();
  expect(within(limit).getByRole('button', { name: 'Resume' })).toBeOnTheScreen();
  const failed = screen.getByLabelText('Turn failed');
  expect(within(failed).getByText('The build failed: a required export is missing.')).toBeOnTheScreen();
  expect(within(failed).queryByRole('button', { name: 'Retry' })).not.toBeOnTheScreen();
  expect(screen.getByText('Queue paused')).toBeOnTheScreen();
  expect(screen.getByText('Then check keyboard navigation.')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Resume the queue' }));
  await settle(world.scheduler);
  expect(world.called('sessions.queue.resume').map(call => call.params)).toEqual([{ sessionId: 'session-rich' }]);
  expect(screen.queryByText(/^Queue paused/)).not.toBeOnTheScreen();
});

test('a chat sign-in the machine saved but could not activate says why for 6 s (20 words at about 200 words a minute)', async () => {
  const world = await launchChat({}, { workspace: 'sign-in-refusal' });
  await world.openChat('session-sign-in-refusal');
  expect(screen.getByText('Sign in to Claude Code on Demo')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Sign in' }));
  await presentSheets();
  await settle(world.scheduler);
  let started: SignInProgress | null = null;
  const watch = world.source.subscribe('accounts.signin', { provider: 'claude' }, { snapshot: value => { started = value; }, event: value => { started = value; } });
  await settle(world.scheduler);
  watch.close();
  const refusal = '1 running session uses this account; stop it first';
  const landed = { ...started!, state: 'succeeded' as const, accountId: 'landed', reason: 'account_in_use', error: refusal };
  await act(async () => {
    for (const entry of world.subscribes) if (entry.topic === 'accounts.signin') (entry.handlers as SubscriptionHandlers<'accounts.signin'>).event?.(landed, '99');
  });
  await settle(world.scheduler);
  const notice = `Signed in, but not activated: ${refusal}`;
  expect(screen.getAllByText(notice)).toHaveLength(1);
  await act(async () => { jest.advanceTimersByTime(1700); });
  expect(screen.getByText(notice)).toBeOnTheScreen();
  await act(async () => { jest.advanceTimersByTime(4300); });
  expect(screen.queryByText(notice)).not.toBeOnTheScreen();
});

// Wiring gap 6. Defects: a timed question without its countdown, a countdown that does not tick,
// or Keep open not sent for the current run.
test('a question with a deadline counts down and Keep open asks the daemon to keep it', async () => {
  const timed = (): HostSession => {
    const value = crafted();
    return { ...value, session: { ...value.session, id: 'timed', pendingQuestion: { requestId: 'q-1', title: 'Pick one', autoResolveAt: Date.now() + 42_900, questions: [{ id: 'x', prompt: 'Which?', multiSelect: false, allowCustom: false, options: [{ id: 'a', label: 'A' }] }] } } };
  };
  // The fake clock moves under 0.9 s between serving the snapshot and the first paint.
  const world = await launchChat({ timed });
  await world.openChat('timed');
  expect(screen.getByText('Skips in 0:42')).toBeOnTheScreen();
  // The shared 1 Hz clock ticks on its own phase, so two seconds hold at least one tick.
  await act(async () => { jest.advanceTimersByTime(2000); });
  expect(screen.getByText(/^Skips in 0:4[01]$/)).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Keep open' }));
  await settle(world.scheduler);
  expect(world.called('sessions.keepQuestionOpen').map(call => call.params)).toEqual([{ sessionId: 'timed', runId: 'run-2', requestId: 'q-1' }]);
});

// D243, D113. Defects: the composer misses a harness switch waiting on the running turn, a turn
// that carried a handoff loses its marker, the marker reads "· 0 omitted", or a marker too long
// for its line runs past the screen's edge instead of ending in an ellipsis.
test('a switch waiting on the running turn shows over the composer, and handed-over turns say where they came from', async () => {
  const handed = (): HostSession => {
    const value = crafted();
    return { ...value, session: { ...value.session, id: 'handed', harness: 'codex', model: 'codex:gpt-5.4', blocks: [
      { id: 'ask-0', role: 'user', text: 'Start on Pi', turn: { runId: 'run-0', state: 'settled' }, turnModel: { harness: 'pi', id: 'pi:default', name: 'Default' } },
      { id: 'reply-0', role: 'assistant', text: 'Started.' },
      { id: 'ask-1', role: 'user', text: 'Go on in Codex', turn: { runId: 'run-1', state: 'settled' }, turnModel: { harness: 'codex', id: 'codex:gpt-5.4', name: 'GPT-5.4' }, handoff: { from: 'pi', model: 'pi:default', messages: 2, omitted: 0 } },
      { id: 'reply-1', role: 'assistant', text: 'Went on.' },
      { id: 'ask-2', role: 'user', text: 'Finish in Claude', turn: { runId: 'run-2', state: 'running' }, turnModel: { harness: 'claude', id: 'claude:opus-5-5', name: 'Claude Opus 5.5' }, handoff: { from: 'codex', model: 'codex:gpt-5.4', messages: 4, omitted: 1 } },
      { id: 'reply-2', role: 'assistant', text: 'Working', streaming: true },
    ] } };
  };
  const world = await launchChat({ handed });
  await world.openChat('handed');
  await showWholeTranscript();
  expect(screen.getByText('Continued from Pi · 2 messages')).toBeOnTheScreen();
  const marker = screen.getByText('Continued from Codex · 4 messages · 1 omitted');
  expect(marker.props.numberOfLines).toBe(1);
  expect(StyleSheet.flatten(marker.props.style)).toMatchObject({ flexShrink: 1 });
  expect(screen.getByText('Switches to Codex after this turn')).toBeOnTheScreen();
  world.resnapshot({ ...handed(), revision: 2, status: 'idle', runId: null, session: { ...handed().session, busy: false, blocks: handed().session.blocks!.map(block => block.id === 'ask-2' ? { ...block, turn: { runId: 'run-2', state: 'settled' } } : block) } }, '2');
  await settle(world.scheduler);
  expect(screen.queryByText('Switches to Codex after this turn')).not.toBeOnTheScreen();
});

// Carry-over from 3.3 and D50; owner, 2026-10-13, for the wave. Defects: a steer splitting the
// running turn (two work rows), the working status without its wave, or a streaming reply without
// its caret.
test('a steer stays in the running turn; its work row waves and the reply shows a caret', async () => {
  const world = await launch();
  await openRow(world, 'Review minicode · 3');
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Ship it');
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(world.scheduler, 120);
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Also run the tests');
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(world.scheduler, 120);
  expect(world.called('sessions.steer')).toHaveLength(1);
  expect(screen.getByText('Steered')).toBeOnTheScreen();
  expect(screen.getAllByTestId('work-row')).toHaveLength(1);
  expect(screen.queryAllByTestId('wave', { includeHiddenElements: true })).toHaveLength(1);
  await swipeBack(); await settle(world.scheduler);
  await world.openChat('crafted');
  expect(screen.getByTestId('caret', { includeHiddenElements: true })).toBeOnTheScreen();
  world.resnapshot({ ...crafted(), revision: 2, status: 'idle', runId: null, session: { ...crafted().session, busy: false, blocks: crafted().session.blocks!.map(block => block.id === 'reply-2' ? { ...block, streaming: false } : block.id === 'ask-2' ? { ...block, turn: { runId: 'run-2', state: 'settled' } } : block) } }, '2');
  await settle(world.scheduler);
  expect(screen.queryByTestId('caret', { includeHiddenElements: true })).not.toBeOnTheScreen();
  expect(screen.queryAllByTestId('wave', { includeHiddenElements: true })).toHaveLength(0);
});

// R9, task 4.1. Defects: an archived chat with a composer, Unarchive not sent, the ••• menu
// offering Pin or Remind on an archived session, or a deleted chat left open.
test('an archived chat shows the Unarchive bar, its menu has only Rename, Unarchive and Delete, and Delete leaves the chat', async () => {
  const world = await launch();
  await act(async () => { navigationRef.navigate('Chat', { machine: 'mock-local', sessionId: 'session-9' }); });
  await settle(world.scheduler);
  expect(screen.getByText('Archived')).toBeOnTheScreen();
  expect(screen.queryByLabelText('Message')).not.toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Unarchive' }));
  await settle(world.scheduler);
  const projectId = (world.called('sessions.update')[0]!.params as { projectId: string }).projectId;
  expect(world.called('sessions.update').map(call => call.params)).toEqual([{ projectId, sessionId: 'session-9', archived: false }]);
  expect(screen.getByLabelText('Message')).toBeOnTheScreen();
  expect(screen.queryByText('Archived')).not.toBeOnTheScreen();
  await act(async () => { await world.source.call('sessions.update', { projectId, sessionId: 'session-9', archived: true }); });
  await settle(world.scheduler);
  expect(screen.getByText('Archived')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Session actions' }));
  await presentSheets(); await settle(world.scheduler);
  for (const name of ['Rename', 'Delete']) expect(screen.getByRole('button', { name })).toBeOnTheScreen();
  expect(screen.getAllByRole('button', { name: 'Unarchive' })).toHaveLength(2);
  for (const name of ['Pin', 'Remind me', 'Archive']) expect(screen.queryByRole('button', { name })).not.toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Delete' }));
  await presentSheets(); await settle(world.scheduler);
  await fireEvent.press(screen.getAllByRole('button', { name: 'Delete' }).at(-1)!);
  await presentSheets(); await settle(world.scheduler);
  expect(world.called('sessions.delete').map(call => call.params)).toEqual([{ projectId, sessionId: 'session-9' }]);
  expect(navigationRef.getCurrentRoute()?.name).toBe('Home');
});
