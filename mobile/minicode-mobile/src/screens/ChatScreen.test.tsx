import 'expo';
import * as DocumentPicker from 'expo-document-picker';
import '../app/runtime';
import { Profiler } from 'react';
import { AppState, Dimensions, ScrollView } from 'react-native';
import { KeyboardController, KeyboardEvents } from 'react-native-keyboard-controller';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import { fireGestureHandler, getByGestureTestId } from 'react-native-gesture-handler/jest-utils';
import { Gesture, type PanGesture, type TapGesture } from 'react-native-gesture-handler';
import type { HostDataSource, HostStatus, SubscriptionHandlers } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { AgentMessage, Block, HostSession, Job, JobsActiveState, WatchedSession } from '@minicode/protocol';
import { CONNECTING_SHOWN_AFTER_MS, harnessAccess, type SessionRow } from '@minicode/core';
import App from '../../App';
import { navigationRef } from '../app/AppNavigator';
import { disposeMachineData } from '../data/sourceData';
import { saveTranscript } from '../data/transcriptCache';
import { hashString } from '../data/storeKit';
import { loadPrefsSync, prefsSnapshot, updatePrefs } from '../data/prefs';
import { DEMO } from '../testing/chat';
import { launchChat } from '../testing/chatWorld';
import { fakeFileSystem } from '../testing/fakeFileSystem';
import { counted, presentSheets, settle } from '../testing/home';
import { serveDemo } from '../testing/machines';
import { renderCounter } from '../testing/renderCount';
import { presentedSheets } from '@minicode/modals/testing';
import { closeSheet } from '../sheets/sheetContext';
import type { ComposerSheets } from '../chat/Composer';
import { crafted } from '../chat/chat.fixture';

let mockFreeze: { value: boolean };
let mockSheets: ComposerSheets;
const descriptor = { accessModes: ['supervised' as const] };
function openAccess() {
  const access = harnessAccess('supervised', descriptor);
  return mockSheets.access({ selected: access.shown, modes: access.choices });
}
jest.mock('../chat/Transcript', () => {
  const actual = jest.requireActual<typeof import('../chat/Transcript')>('../chat/Transcript');
  const React = jest.requireActual<typeof import('react')>('react');
  return { ...actual, Transcript: (props: Parameters<typeof actual.Transcript>[0]) => {
    mockFreeze = props.inputs.freeze;
    return React.createElement(actual.Transcript, props);
  } };
});
jest.mock('../chat/Composer', () => {
  const actual = jest.requireActual<typeof import('../chat/Composer')>('../chat/Composer');
  const React = jest.requireActual<typeof import('react')>('react');
  return { ...actual, Composer: (props: Parameters<typeof actual.Composer>[0]) => {
    mockSheets = props.sheets;
    return React.createElement(actual.Composer, props);
  } };
});

const ATLAS = 'project-atlas';
/** The sessions the app opened a `session` topic for since subscription `from`, by id. */
const followed = (world: Awaited<ReturnType<typeof launchChat>>, from: number) => new Set(world.subscribes.slice(from).flatMap(entry => entry.topic === 'session' ? [(entry.params as { sessionId: string }).sessionId] : []));

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

test('the owner can set this chat’s fallback model, turn it off, and return to machine defaults', async () => {
  const world = await launchChat();
  await world.openChat('session-rich');
  const openFallback = async () => {
    await fireEvent.press(screen.getByRole('button', { name: 'Session actions' }));
    await presentSheets();
    await settle(world.scheduler);
    await fireEvent.press(screen.getByRole('button', { name: 'Fallback model' }));
    await presentSheets();
  };
  await openFallback();
  expect(screen.getByRole('radio', { name: 'Use machine defaults', checked: true })).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('radio', { name: 'Choose model' }));
  await presentSheets();
  await settle(world.scheduler);
  await fireEvent.press(screen.getByRole('radio', { name: 'Codex' }));
  await fireEvent.press(screen.getByRole('radio', { name: 'GPT-5.4, codex' }));
  await presentSheets();
  await settle(world.scheduler);
  expect(world.called('sessions.update').at(-1)?.params).toMatchObject({
    sessionId: 'session-rich', fallbackModels: [{ harness: 'codex', model: 'codex:gpt-5.4' }],
  });
  await openFallback();
  await fireEvent.press(screen.getByRole('radio', { name: 'Off' }));
  await presentSheets();
  await settle(world.scheduler);
  expect(world.called('sessions.update').at(-1)?.params).toMatchObject({ sessionId: 'session-rich', fallbackModels: [] });
  await openFallback();
  expect(screen.getByRole('radio', { name: 'Off', checked: true })).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('radio', { name: 'Use machine defaults' }));
  await presentSheets();
  await settle(world.scheduler);
  expect(world.called('sessions.update').at(-1)?.params).toMatchObject({ sessionId: 'session-rich', fallbackModels: null });
});

test('opening a saved feed from Home reads its transcript once and its details open during live sync', async () => {
  const world = await launchChat();
  const cached = crafted();
  cached.projectId = ATLAS;
  cached.session.id = 'session-7';
  cached.session.title = 'Saved Atlas feed';
  saveTranscript(DEMO, { session: cached, cursor: 'saved-atlas' });
  const file = `${fakeFileSystem.roots.cache}transcripts/${hashString(DEMO)}/${hashString(cached.session.id)}.json`;
  const reads = () => fakeFileSystem.operations().filter(item => item.op === 'read' && item.uri === file).length;
  const before = reads();
  const row = screen.getByRole('button', { name: /^Review atlas-api · 7, / });
  await fireEvent(row, 'pressIn');
  await fireEvent.press(row);
  await fireEvent(row, 'pressOut');
  expect(screen.getByRole('button', { name: 'Session details' })).toHaveProp('accessibilityHint', 'Saved Atlas feed');
  expect(reads() - before).toBe(1);
  await fireEvent.press(screen.getByRole('button', { name: 'Session details' }));
  await presentSheets();
  expect(presentedSheets()).toHaveLength(1);
  expect(navigationRef.getCurrentRoute()).toMatchObject({ name: 'Chat', params: { sessionId: 'session-7' } });
  await act(async () => closeSheet());
  await settle(world.scheduler);
  expect(screen.getByTestId('transcript')).toBeOnTheScreen();
});

test('Session actions opens while its reminder loads and honours a Remind me tap during the read', async () => {
  const world = await launchChat();
  await world.openChat('session-rich');
  const dueAt = world.scheduler.now() + 60_000;
  await world.source.call('reminders.set', { sessionId: 'session-rich', dueAt });
  const rows = await world.source.call('reminders.list', {});
  let read!: () => void;
  const pending = new Promise<typeof rows>(resolve => { read = () => resolve(rows); });
  const reminders = jest.spyOn(world.source, 'call').mockImplementationOnce(() => pending);
  try {
    const button = screen.getByRole('button', { name: 'Session actions' });
    const before = world.called('reminders.list').length;
    await fireEvent.press(button);
    await fireEvent.press(button);
    await presentSheets();
    expect(presentedSheets()).toHaveLength(1);
    expect(world.called('reminders.list')).toHaveLength(before + 1);
    await fireEvent.press(screen.getByRole('button', { name: 'Remind me' }));
    expect(presentedSheets()).toHaveLength(1);
    await act(async () => { read(); });
    await presentSheets();
    await fireEvent.press(screen.getByRole('button', { name: 'Clear reminder' }));
    await settle(world.scheduler);
    expect(world.called('reminders.clear').at(-1)?.params).toEqual({ sessionId: 'session-rich', expectedDueAt: dueAt });
  } finally { reminders.mockRestore(); }
});

test.each(['ordinary', 'after-close'] as const)('a %s chat request closed before presentation releases only its own freeze', async kind => {
  const world = await launchChat();
  await world.openChat('session-2');
  let done = false;
  await act(async () => {
    const waiting = kind === 'ordinary' ? openAccess() : mockSheets.open('attach', { mcp: false });
    void waiting.then(() => { done = true; });
    await Promise.resolve(); await Promise.resolve();
    closeSheet();
  });
  expect(done).toBe(true);
  expect(mockFreeze.value).toBe(false);
  await presentSheets();
  expect(presentedSheets()).toHaveLength(0);
});

test.each(['ordinary', 'after-close'] as const)('a duplicate %s request cannot unfreeze the active original sheet', async kind => {
  const world = await launchChat();
  await world.openChat('session-2');
  const open = () => kind === 'ordinary' ? openAccess() : mockSheets.open('attach', { mcp: false });
  await act(async () => { void open(); });
  await presentSheets();
  expect(mockFreeze.value).toBe(true);
  let duplicateDone = false;
  await act(async () => { void open().then(() => { duplicateDone = true; }); });
  expect(duplicateDone).toBe(true);
  expect(mockFreeze.value).toBe(true);
  await act(async () => closeSheet());
  expect(mockFreeze.value).toBe(false);
});

test('closing a pushed sheet keeps the original frozen and leaving chat clears the stack', async () => {
  const world = await launchChat();
  await world.openChat('session-2');
  await act(async () => { void openAccess(); });
  await presentSheets();
  const original = presentedSheets()[0];
  const pushAttach = async () => {
    await act(async () => { void mockSheets.open('attach', { mcp: false }, 'push'); });
    await presentSheets();
    expect(presentedSheets()).toHaveLength(2);
    expect(presentedSheets()[0]).toBe(original);
    expect(mockFreeze.value).toBe(true);
  };
  await pushAttach();
  await act(async () => closeSheet());
  expect(presentedSheets()).toEqual([original]);
  expect(mockFreeze.value).toBe(true);
  await pushAttach();
  await act(async () => navigationRef.navigate('Notes'));
  expect(presentedSheets()).toHaveLength(0);
  expect(mockFreeze.value).toBe(false);
});

test.each(['closed', 'hiding'] as const)('the attach flow waits for dismissal before opening the native file picker with the keyboard %s', async keyboard => {
  const picker = jest.spyOn(DocumentPicker, 'getDocumentAsync').mockResolvedValue({ canceled: true, assets: null });
  const world = await launchChat();
  await world.openChat('session-2');
  const visible = jest.mocked(KeyboardController.isVisible).mockReturnValue(keyboard === 'hiding');
  const events = jest.mocked(KeyboardEvents.addListener).mockClear();
  await fireEvent.press(screen.getByRole('button', { name: 'Attach' }));
  await presentSheets();
  const sheet = presentedSheets()[0];
  const finish = sheet.dismiss.getMockImplementation()!;
  sheet.dismiss.mockImplementation(() => {});
  await fireEvent.press(screen.getByRole('button', { name: 'Files' }));
  expect(picker).not.toHaveBeenCalled();
  expect(mockFreeze.value).toBe(keyboard === 'closed');
  await act(async () => finish());
  if (keyboard === 'hiding') {
    expect(picker).not.toHaveBeenCalled();
    visible.mockReturnValue(false);
    await act(async () => {
      for (const [event, listener] of events.mock.calls) if (event === 'keyboardDidHide') listener(KeyboardController.state());
    });
  }
  expect(mockFreeze.value).toBe(false);
  expect(picker).toHaveBeenCalledTimes(1);
  picker.mockRestore();
});

// D237 placement and row status. Defects: a child lands under the turn after the one that started
// it, a settled child opens its session, an agent's report shows as a bubble or vanishes, or its
// reply merges into the earlier turn. A rowed agent's report draws no separate row or chevron.
test("a parent's agents sit under the turn that started them, and only the running one is followed", async () => {
  const world = await launchChat({}, { scenario: 'agents' });
  // Home loads its top rows in the background; only what the chat opens counts here.
  const before = world.subscribes.length;
  await world.openChat('agent-parent', ATLAS);
  await settle(world.scheduler);
  const first = within(screen.getByTestId('agents:0'));
  expect(first.getAllByRole('button').map(row => row.props.accessibilityLabel)).toEqual(['Token fixer, Done', 'Docs updater, Waiting for approval…']);
  expect(screen.queryByTestId('agents:1')).toBeNull();
  expect(within(screen.getByTestId('agents:2')).getByRole('button').props.accessibilityLabel).toBe('Test writer, Exploring project…');
  const subscribed = followed(world, before);
  // The running agent for its live words, the waiting one for its request's card; the settled one not at all.
  expect(subscribed.has('agent-test-writer')).toBe(true);
  expect(subscribed.has('agent-docs-updater')).toBe(true);
  expect(subscribed.has('agent-token-fixer')).toBe(false);
  // The report is its collapsed row, not a bubble; its reply keeps its own turn, between the first turn's rows and the third's.
  expect(screen.queryByText(/<minicode/)).toBeNull();
  expect(screen.queryByText('Token refresh now retries once on a 401; the race is fixed.')).toBeNull();
  expect(within(screen.getByTestId('turn:user:agent-parent-report')).queryByRole('button')).toBeNull();
  const ids = screen.getAllByTestId(/^turn:/).map(item => item.props.testID);
  expect(ids.indexOf('turn:agent:agent-parent-report')).toBe(ids.indexOf('turn:user:agent-parent-report') + 1);
  expect(screen.getByText(/^Token fixer is done/)).toBeTruthy();
  expect(screen.queryByRole('button', { name: /^Reply from/ })).toBeNull();
  await fireEvent.press(screen.getByRole('button', { name: 'Token fixer, Done' }));
  expect(navigationRef.getCurrentRoute()?.params).toMatchObject({ sessionId: 'agent-token-fixer', projectId: ATLAS });
});

// Owner 2026-10-24: a report updates its sender's row however late it arrives.
test("a late report updates its sender's row", async () => {
  const T = 1791460500000;
  const outcome: AgentMessage = { version: 1, kind: 'outcome', status: 'settled', from: 'agent-token-fixer', to: 'agent-parent', body: 'The race is fixed.' };
  const parent = (): HostSession => ({
    app: 'minicode', projectId: ATLAS, revision: 1, status: 'idle', createdAt: T, updatedAt: T + 36000,
    session: { id: 'agent-parent', cwd: '/Users/demo/code/atlas', harness: 'claude', model: 'claude:opus-5-5', modelSettings: {}, runtimeMode: 'supervised', title: 'Harden token refresh', blocks: [
      { id: 'ask', role: 'user', text: 'Fix the race.', turn: { runId: 'run-1', state: 'settled' }, startedAt: T + 1000, durationMs: 1000 },
      { id: 'ask-reply', role: 'assistant', text: 'Started Token fixer.' },
      { id: 'more', role: 'user', text: 'Anything else?', turn: { runId: 'run-2', state: 'settled' }, startedAt: T + 15000, durationMs: 1000 },
      { id: 'more-reply', role: 'assistant', text: 'Waiting on it.' },
      { id: 'report', role: 'user', text: '<minicode>', agentMessages: [outcome], turn: { runId: 'run-3', state: 'settled' }, startedAt: T + 20000, durationMs: 1000 },
      { id: 'report-reply', role: 'assistant', text: 'It is done.' },
    ] },
  });
  const world = await launchChat({ 'agent-parent': parent }, { scenario: 'agents' });
  await world.openChat('agent-parent', ATLAS);
  await settle(world.scheduler);
  expect(screen.queryByRole('button', { name: /^Reply from/ })).toBeNull();
  const report = within(screen.getByTestId('turn:user:report'));
  expect(report.queryByRole('button')).toBeNull();
  expect(screen.getByRole('button', { name: 'Token fixer, Done' })).toBeOnTheScreen();
  const next = parent();
  await act(async () => world.resnapshot({ ...next, revision: 2, session: { ...next.session, blocks: [
    ...next.session.blocks!,
    { id: 'report-2', role: 'user', text: '<minicode>', agentMessages: [outcome], acceptedAt: T + 40000 },
  ] } }, '2'));
  await settle(world.scheduler);
  expect(screen.getByRole('button', { name: 'Token fixer, Done' })).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: /^Report from Token fixer/ })).toBeNull();
});

// A report on its way into a running turn updates its existing row, but a held or uncertain
// report must stay reachable so Discard can release the queue.
test.each(['steering', 'paused', 'uncertain'] as const)('a rowed report is visible only when held or uncertain (%s)', async state => {
  const value = (): HostSession => ({
    app: 'minicode', projectId: ATLAS, revision: 1, createdAt: 1791460500000, updatedAt: 1791460540000,
    status: state === 'steering' ? 'running' : 'idle', runId: state === 'steering' ? 'parent-run' : null,
    session: { id: 'agent-parent', cwd: '/Users/demo/code/atlas', harness: 'claude', model: 'claude:opus-5-5', modelSettings: {}, runtimeMode: 'supervised', title: 'Parent',
      busy: state === 'steering', queueStatus: 'paused', uncertainQueueIds: state === 'uncertain' ? ['held-report'] : [],
      blocks: [{ id: 'ask', role: 'user', text: 'Fix the race', startedAt: 1791460501000, turn: { runId: 'parent-run', state: state === 'steering' ? 'running' : 'stopped' } }],
      queuedMessages: [{ id: 'held-report', text: '<minicode>', attachments: [], followUp: 'steer',
        agentMessages: [{ version: 1, kind: 'outcome', from: 'agent-token-fixer', to: 'agent-parent', body: 'Done.', status: 'settled' }] }],
    },
  });
  const world = await launchChat({ 'agent-parent': value }, { scenario: 'agents' });
  await world.openChat('agent-parent', ATLAS);
  const tx = within(screen.getByTestId('transcript'));
  expect(tx.getByRole('button', { name: 'Token fixer, Done' })).toBeOnTheScreen();
  expect(tx.queryAllByTestId('incoming-bubble')).toHaveLength(state === 'steering' ? 0 : 1);
  expect(!!tx.queryByRole('button', { name: 'Discard' })).toBe(state !== 'steering');
});

// Child sessions keep their parent identity but expose the normal composer, without Operator.
test("an agent's thread has a composer, names its parent and shows its task from the parent", async () => {
  const world = await launchChat({}, { scenario: 'agents' });
  await world.openChat('agent-token-fixer', ATLAS);
  expect(screen.getByLabelText('Message')).toBeOnTheScreen();
  expect(screen.getByLabelText('Session details').props.accessibilityHint).toBe('Token fixer');
  expect(screen.getAllByText('Harden token refresh').length).toBeGreaterThan(0);
  expect(screen.getByRole('button', { name: 'Message from Harden token refresh' })).toBeOnTheScreen();
  expect(screen.getByText('Fix the token refresh race in src/auth/refresh.ts.')).toBeTruthy();
  expect(screen.queryByText(/<minicode/)).toBeNull();
  expect(screen.queryByTestId('agent-runtime')).toBeNull();
  expect(screen.getByRole('button', { name: 'Model: Claude Opus 5.5' })).toBeOnTheScreen();
  // Its own agent, the grandchild, waits on a question.
  expect(screen.getByRole('button', { name: 'Fixture builder, Asking a question…' })).toBeTruthy();
  await fireEvent.press(screen.getByRole('button', { name: 'Message from Harden token refresh' }));
  await settle(world.scheduler);
  expect(navigationRef.getCurrentRoute()?.params).toMatchObject({ sessionId: 'agent-parent', projectId: ATLAS });
});

test("a child can retry its failed turn without losing its draft", async () => {
  await updatePrefs({ undoSend: false });
  const failed = (): HostSession => ({
    app: 'minicode', projectId: ATLAS, revision: 1, createdAt: 0, updatedAt: 1000, status: 'idle',
    session: { id: 'agent-token-fixer', title: 'Token fixer', parentSessionId: 'agent-parent', cwd: '/Users/demo/code/atlas',
      harness: 'claude', model: 'claude:opus-5-5', modelSettings: {}, runtimeMode: 'supervised', blocks: [
        { id: 'failed', role: 'user', text: 'Check the token race', startedAt: 1000, turn: { runId: 'failed-run', state: 'failed', error: 'Mock failure' } },
      ] },
  });
  const world = await launchChat({ 'agent-token-fixer': failed }, { scenario: 'agents' });
  await world.openChat('agent-token-fixer', ATLAS);
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Keep this draft');
  await fireEvent.press(within(screen.getByLabelText('Turn failed')).getByRole('button', { name: 'Retry' }));
  await settle(world.scheduler);
  expect(world.called('sessions.send').map(call => call.params)).toEqual([{ sessionId: 'agent-token-fixer', text: 'Check the token race', followUp: 'steer' }]);
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('Keep this draft');
});

// A mounted composer is not enough: child dispatch must reach the daemon, for either follow-up policy.
test.each(['steer', 'queue'] as const)("a child can %s and stop its running turn", async followUp => {
  await updatePrefs({ followUp, undoSend: false });
  const world = await launchChat({}, { scenario: 'agents' });
  await world.openChat('agent-test-writer', ATLAS);
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Check the boundary case');
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(world.scheduler);
  expect(world.called(followUp === 'steer' ? 'sessions.steer' : 'sessions.queue').map(call => call.params)).toEqual([
    { sessionId: 'agent-test-writer', text: 'Check the boundary case', ...(followUp === 'queue' ? { followUp } : {}) },
  ]);
  await fireEvent.press(screen.getByRole('button', { name: 'Stop' }));
  await settle(world.scheduler);
  expect(world.called('sessions.cancel').map(call => call.params)).toEqual([{ sessionId: 'agent-test-writer', runId: 'run-agent-test-writer' }]);
});

test('a child configures its chosen model before sending, and never offers Operator', async () => {
  await updatePrefs({ undoSend: false });
  const world = await launchChat({}, { scenario: 'agents' });
  await world.openChat('agent-token-fixer', ATLAS);
  await fireEvent.press(screen.getByRole('button', { name: 'Attach' }));
  await presentSheets(); await settle(world.scheduler);
  expect(screen.queryByRole('button', { name: 'Operator' })).toBeNull();
  await act(async () => closeSheet());
  await presentSheets();
  await fireEvent.press(screen.getByRole('button', { name: 'Model: Claude Opus 5.5' }));
  await presentSheets(); await settle(world.scheduler);
  await fireEvent.press(screen.getByRole('radio', { name: 'Codex' }));
  await fireEvent.press(screen.getByRole('radio', { name: 'GPT-5.4, codex' }));
  await settle(world.scheduler);
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Try this model');
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(world.scheduler);
  const writes = world.calls.filter(call => call.method === 'sessions.configure' || call.method === 'sessions.send');
  expect(writes.map(call => call.method)).toEqual(['sessions.configure', 'sessions.send']);
  expect(writes[0]!.params).toMatchObject({ sessionId: 'agent-token-fixer', harness: 'codex', model: 'codex:gpt-5.4' });
  expect(writes[1]!.params).toMatchObject({ sessionId: 'agent-token-fixer', text: 'Try this model' });
});

// R7: the Operator chat shows the requests of the sessions it drives. Defect: the chat never asks
// the index which sessions its Operator drives, so a driven session's request reaches only its own chat.
test("an Operator's chat shows a request of the session it watches, labelled by its project", async () => {
  const world = await launchChat({}, { scenario: 'agents' });
  await world.source.call('sessions.send', { sessionId: 'session-rich', text: 'question' });
  await settle(world.scheduler, 360);
  await world.openChat('agent-operator', 'project-notes');
  await settle(world.scheduler);
  expect(screen.getByText('minicode · Polish the session sidebar')).toBeTruthy();
  expect(screen.getByRole('button', { name: 'Allow' })).toBeEnabled();
});

// Owner 2026-10-13: the agents bubble. Defects: it shows on a chat without agents, the tap opens
// nothing or another sheet, or a drag's corner is lost.
test("a parent's chat floats its agents, whose tap opens the agents sheet and whose drag keeps its corner", async () => {
  const world = await launchChat({}, { scenario: 'agents' });
  await world.openChat('agent-parent', ATLAS);
  await settle(world.scheduler);
  expect(screen.getByTestId('agent-bubble').props.accessibilityLabel).toBe('Agents, 1 working of 3');
  await act(async () => { fireGestureHandler<TapGesture>(getByGestureTestId('agent-bubble tap')); });
  await presentSheets(); await settle(world.scheduler);
  expect(screen.getByTestId('agents-sheet')).toBeTruthy();
  // The sheet draws over the transcript, which has the same row.
  await fireEvent.press(screen.getByRole('button', { name: 'Docs updater, Waiting for approval' }));
  await presentSheets(); await settle(world.scheduler);
  expect(screen.queryByTestId('agents-sheet')).toBeNull();
  expect(navigationRef.getCurrentRoute()?.params).toMatchObject({ sessionId: 'agent-docs-updater', projectId: ATLAS });
  // An agent without agents of its own has no bubble.
  expect(screen.queryByTestId('agent-bubble')).toBeNull();

  expect(prefsSnapshot().prefs.agentBubble).toBe('top-left');
  await act(async () => { navigationRef.goBack(); });
  await settle(world.scheduler);
  await act(async () => { fireGestureHandler<PanGesture>(getByGestureTestId('agent-bubble drag'), [{ translationX: 0, translationY: 0 }, { translationX: 700, translationY: 1300 }]); jest.runAllTicks(); });
  expect(prefsSnapshot().prefs.agentBubble).toBe('bottom-right');
  // And it is on disk.
  await act(async () => { loadPrefsSync(); });
  expect(prefsSnapshot().prefs.agentBubble).toBe('bottom-right');
});

test("a chat's jobs bubble opens its jobs sheet, whose row closes it and opens that job", async () => {
  const world = await launchChat({}, { scenario: 'agents' });
  const subscribe = world.source.subscribe.bind(world.source);
  const job: Job = { id: 'job-gate', seq: 1, role: 'local', app: 'minicode', cwd: '/work/atlas', title: 'Full gate', sessionId: 'agent-parent', status: 'running', createdAt: 1, updatedAt: 1 };
  const jobs: JobsActiveState = { slots: 2, paused: false, running: [job], queued: [], recent: [], otherAppsRunning: 0, otherAppsQueued: 0, updateReserved: false, acceptRemote: false, battery: { kind: 'none' }, remoteMachines: [] };
  world.source.subscribe = ((topic, params, handlers, options) => {
    if (topic !== 'jobs.active') return subscribe(topic, params, handlers, options);
    queueMicrotask(() => (handlers as SubscriptionHandlers<'jobs.active'>).snapshot(jobs, '1'));
    return { close() {}, restart() {}, input() {} };
  }) as HostDataSource['subscribe'];
  await world.openChat('agent-parent', ATLAS);
  await settle(world.scheduler);
  expect(screen.getByTestId('job-bubble').props.accessibilityLabel).toBe('Jobs, 1 active of 1');
  await act(async () => { fireGestureHandler<TapGesture>(getByGestureTestId('job-bubble tap')); });
  await presentSheets(); await settle(world.scheduler);
  await fireEvent.press(within(screen.getByTestId('jobs-sheet')).getByRole('button', { name: 'Full gate, Running' }));
  await presentSheets(); await settle(world.scheduler);
  expect(screen.queryByTestId('jobs-sheet')).toBeNull();
  expect(navigationRef.getCurrentRoute()).toMatchObject({ name: 'JobDetail', params: { machine: DEMO, jobId: 'job-gate' } });
});

test('a working task pill stays interactive beside the working agent and message pills', async () => {
  const dimensions = { window: Dimensions.get('window'), screen: Dimensions.get('screen') };
  const appState = AppState.currentState;
  const anchor = prefsSnapshot().prefs.agentBubble;
  try {
    const viewport = { width: 375, height: 812, scale: 3, fontScale: 1 };
    Dimensions.set({ window: viewport, screen: viewport });
    AppState.currentState = 'active';
    updatePrefs({ agentBubble: 'top-right' });
    const parent = (): HostSession => ({
      app: 'minicode', projectId: ATLAS, revision: 1, createdAt: 1, updatedAt: 2, status: 'idle',
      session: { id: 'agent-parent', cwd: '/Users/demo/code/atlas', harness: 'claude', model: 'claude:opus-5-5', modelSettings: {}, runtimeMode: 'supervised', title: 'Parent', blocks: [
        { id: 'ask', role: 'user', text: 'Fix the race' },
        { id: 'more', role: 'user', text: 'Cover it with a regression test' },
        { id: 'tasks', role: 'tasks', text: 'Tasks', items: [{ status: 'in_progress', text: 'Add regression test' }] },
      ] },
    });
    const world = await launchChat({ 'agent-parent': parent }, { scenario: 'agents' });
    await world.openChat('agent-parent', ATLAS);
    expect(screen.getByRole('button', { name: 'Agents, 1 working of 3' })).toBeOnTheScreen();
    expect(screen.getByRole('button', { name: 'Your messages, 2' })).toBeOnTheScreen();
    expect(screen.getByRole('button', { name: 'Tasks, 1 total, 1 in progress' })).toBeOnTheScreen();
    for (const [id, width] of [['agent-pill', 44], ['pinned-pill', 100]] as const) {
      await fireEvent(screen.getByTestId(`${id}-orbit`), 'layout', { nativeEvent: { layout: { width, height: 44 } } });
      expect(screen.getByTestId(`${id}-light`)).toBeOnTheScreen();
    }
    await fireEvent(screen.getByTestId('agent-bubbles'), 'layout', { nativeEvent: { layout: { width: 204, height: 44 } } });
    await act(async () => { fireGestureHandler<PanGesture>(getByGestureTestId('pinned-bubble drag'), [{ translationX: 0, translationY: 0 }, { translationX: -175, translationY: 650 }]); jest.runAllTicks(); });
    expect(prefsSnapshot().prefs.agentBubble).toBe('bottom-left');
    expect(screen.queryByTestId('pinned-tasks')).toBeNull();
    await act(async () => { fireGestureHandler<TapGesture>(getByGestureTestId('pinned-bubble tap')); });
    await presentSheets();
    await settle(world.scheduler);
    expect(within(screen.getByTestId('pinned-tasks')).getByLabelText('In progress: Add regression test')).toBeOnTheScreen();
  } finally {
    await act(async () => { Dimensions.set(dimensions); updatePrefs({ agentBubble: anchor }); });
    AppState.currentState = appState;
  }
});

// D108. Defect: every list update of an agent, though it changes nothing the bubble draws, re-renders
// the bubbles and rebuilds their gestures, which the gesture handler then attaches again.
test("an agent's update that changes nothing the bubble draws leaves its gestures alone", async () => {
  const world = await launchChat({}, { scenario: 'agents' });
  await world.openChat('agent-parent', ATLAS);
  await settle(world.scheduler);
  const pans = jest.spyOn(Gesture, 'Pan');
  await act(async () => { await world.source.call('sessions.update', { projectId: ATLAS, sessionId: 'agent-token-fixer', title: 'Token mender' }); });
  await settle(world.scheduler);
  expect(screen.getByRole('button', { name: 'Token mender, Done' })).toBeTruthy();
  expect(screen.getByTestId('agent-bubble').props.accessibilityLabel).toBe('Agents, 1 working of 3');
  expect(pans).not.toHaveBeenCalled();
});

// Owner 2026-10-23: on the phone the bubble is the only way to the agents sheet, so with no agent
// working it stays. Defects: it hides, or counts a working agent while one only waits on the owner.
test('with no workers the pill stays and counts the agent waiting on the owner, beside pending interaction and transcript history access', async () => {
  const world = await launchChat({}, { scenario: 'agents' });
  await world.source.call('sessions.cancel', { sessionId: 'agent-test-writer' });
  await world.openChat('agent-parent', ATLAS);
  await settle(world.scheduler);
  expect(screen.getByTestId('agent-bubble').props.accessibilityLabel).toBe('Agents, 1 waiting for you of 3');
  expect(screen.getByRole('button', { name: 'Docs updater, Waiting for approval…' })).toBeTruthy();
  expect(screen.getAllByRole('button', { name: 'Allow' }).length).toBeGreaterThan(0);
  await fireEvent.press(screen.getByRole('button', { name: 'Token fixer, Done' }));
  expect(navigationRef.getCurrentRoute()?.params).toMatchObject({ sessionId: 'agent-token-fixer', projectId: ATLAS });
});

// Mockup 05 · Crew. Defects: a Claude Code run joins neither the bubble nor its turn's rows, or its
// row opens nothing or another page, or the run's page does not go back to the chat.
test("a harness's own run floats in the bubble and sits in its turn, and its row opens its read-only page", async () => {
  const session = (): HostSession => ({
    app: 'minicode', projectId: 'project-minicode', revision: 1, status: 'running', runId: 'run-1', createdAt: 1791460800000, updatedAt: 1791460900000,
    session: { id: 'session-2', cwd: '/Users/demo/code/minicode', harness: 'claude', model: 'claude:opus-5-5', modelSettings: {}, runtimeMode: 'supervised', title: 'Fix ticket refresh race', busy: true, blocks: [
      { id: 'ask', role: 'user', text: 'Find every refresh path.', turn: { runId: 'run-1', state: 'running' }, startedAt: 1791460850000 },
      { id: 'run-trace', role: 'tool', title: 'Task: Trace ticket refresh paths', kind: 'task', status: 'in_progress', agentRun: { name: 'Trace ticket refresh paths', model: 'claude-haiku-4-5', steps: [{ id: 'step', kind: 'tool', text: 'Read src/auth.ts', toolKind: 'read', status: 'in_progress' }] } },
    ] },
  });
  const world = await launchChat({ 'session-2': session });
  await world.openChat('session-2');
  expect(screen.getByTestId('agent-bubble').props.accessibilityLabel).toBe('Agents, 1 working of 1');
  await fireEvent.press(within(screen.getByTestId('agents:0')).getByRole('button', { name: 'Trace ticket refresh paths, Reading file…' }));
  await settle(world.scheduler);
  expect(navigationRef.getCurrentRoute()).toMatchObject({ name: 'Run', params: { sessionId: 'session-2', runId: 'run-trace' } });
  expect(screen.getByRole('header', { name: 'Trace ticket refresh paths' })).toBeOnTheScreen();
  await act(async () => { navigationRef.goBack(); });
  await settle(world.scheduler);
  expect(navigationRef.getCurrentRoute()?.name).toBe('Chat');
});

test('a heavy 88-prompt 22-agent chat keeps fetched history scrollable while Reconnecting and avoids transcript-wide re-renders across agent updates and reconnect', async () => {
  const START = Date.UTC(2026, 10, 1, 9, 0, 0);
  const PROJECT = 'project-minicode';
  const CWD = '/Users/demo/code/minicode';
  const longUserText = Array.from({ length: 180 }, (_, i) => `Line ${i}: inspect src/module${i % 10}.ts and https://example.invalid/doc/${i % 10}`).join('\n');
  const longReply = [
    '## Summary',
    '',
    ...Array.from({ length: 8 }, (_, i) => `${i + 1}. Check \`src/chat/part${i}.ts\` and [PR #${100 + i}](https://github.com/acme/minicode/pull/${100 + i}).`),
  ].join('\n');
  const blocks: Block[] = [];
  for (let p = 0; p < 88; p++) {
    const at = START + p * 60_000;
    blocks.push({
      id: `u-${p}`, role: 'user',
      text: p === 85 ? longUserText : `Prompt ${p}: see https://github.com/acme/minicode/issues/${p + 1}`,
      startedAt: at, durationMs: 10_000, turn: { runId: `run-${p}`, state: 'settled' },
      ...(p === 40 ? { handoff: { from: 'claude' as const, messages: 40, omitted: 0 } } : {}),
      ...(p === 87 ? {
        attachments: [
          { kind: 'image' as const, blobId: '00000000-0000-4000-8000-000000000087', name: 'shot.png', mimeType: 'image/png', size: 1024 },
          { kind: 'file' as const, path: '/synthetic/notes.md', name: 'notes.md', mimeType: 'text/markdown', size: 512 },
        ],
      } : {}),
    });
    if (p >= 60) {
      blocks.push(
        { id: `reason-${p}`, role: 'reasoning', text: `Thinking step for prompt ${p}.` },
        { id: `tool-${p}`, role: 'tool', title: `Read src/file${p}.ts`, kind: 'read', status: 'completed' },
      );
    }
    if (p === 87) {
      blocks.push({
        id: 'tasks-final', role: 'tasks', explanation: 'Checklist',
        items: [{ text: 'First task', status: 'completed' }, { text: 'Second task', status: 'in_progress' }],
      });
    }
    blocks.push({ id: `a-${p}`, role: 'assistant', text: p >= 83 ? longReply : `Completed prompt ${p}.` });
  }
  const agents: SessionRow[] = Array.from({ length: 22 }, (_, i) => ({
    id: `child-agent-${i}`, projectId: PROJECT, parentSessionId: 'heavy-session', title: `Agent ${i}`, cwd: CWD,
    harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised', status: i === 21 ? 'running' : 'idle',
    revision: 1, createdAt: START + (66 + i) * 60_000 + 5_000, updatedAt: START + (66 + i) * 60_000 + 10_000,
    needsInput: false, draft: false, latestTurn: { runId: `cr-${i}`, state: i === 21 ? 'running' : 'settled', dispatchedAt: START + (66 + i) * 60_000 + 5_000 },
  }));
  const watched: WatchedSession[] = agents.map(a => ({ sessionId: a.id, relation: 'child' as const, reports: false }));
  const heavy: HostSession = {
    app: 'minicode', projectId: PROJECT, revision: 1, createdAt: START, updatedAt: START + 88 * 60_000, status: 'idle',
    session: { id: 'heavy-session', cwd: CWD, harness: 'claude', model: 'claude:opus-5-5', modelSettings: {}, runtimeMode: 'supervised', title: 'Heavy session', busy: false, blocks },
  };

  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  const recorded = counted(source);
  let status: HostStatus | undefined;
  const statusListeners = new Set<(next: HostStatus) => void>();
  const sessionHandlers = new Set<SubscriptionHandlers<'session'>>();
  const watchingHandlers = new Set<SubscriptionHandlers<'agents.watching'>>();
  const listHandlers = new Set<SubscriptionHandlers<'sessions.list'>>();
  const host: HostDataSource = Object.assign(Object.create(recorded.host) as HostDataSource, {
    subscribe: ((topic, params, handler, options) => {
      if (topic === 'session' && (params as { sessionId?: string }).sessionId === 'heavy-session') {
        const own = handler as SubscriptionHandlers<'session'>;
        sessionHandlers.add(own);
        queueMicrotask(() => { if (sessionHandlers.has(own)) own.snapshot({ kind: 'snapshot', value: heavy }, '1'); });
        return { close() { sessionHandlers.delete(own); }, restart() {}, input() {} };
      }
      if (topic === 'agents.watching' && (params as { sessionId?: string }).sessionId === 'heavy-session') {
        const own = handler as SubscriptionHandlers<'agents.watching'>;
        watchingHandlers.add(own);
        queueMicrotask(() => { if (watchingHandlers.has(own)) own.snapshot({ sessions: watched }, '1'); });
        return { close() { watchingHandlers.delete(own); }, restart() {}, input() {} };
      }
      const sub = recorded.host.subscribe(topic, params, handler, options);
      if (topic === 'sessions.list' && (params as { projectId?: string }).projectId === PROJECT) {
        const own = handler as SubscriptionHandlers<'sessions.list'>;
        listHandlers.add(own);
        return { ...sub, close() { listHandlers.delete(own); sub.close(); } };
      }
      return sub;
    }) as HostDataSource['subscribe'],
    onStatus: (listener: (next: HostStatus) => void) => {
      statusListeners.add(listener);
      const off = source.onStatus(next => { if (status === undefined) listener(next); });
      return () => { statusListeners.delete(listener); off(); };
    },
  });
  Object.defineProperty(host, 'status', { get: () => status ?? source.status });
  serveDemo(host);

  const scrollToSpy = jest.spyOn(ScrollView.prototype, 'scrollTo').mockImplementation(() => {});
  const scrollToEndSpy = jest.spyOn(ScrollView.prototype, 'scrollToEnd').mockImplementation(() => {});
  const stringifySpy = jest.spyOn(JSON, 'stringify');
  const counter = renderCounter();
  try {
    await render(<Profiler id="heavy-chat" onRender={counter.onRender}><App /></Profiler>);
    await settle(scheduler);
    await act(async () => {
      for (const agent of agents) for (const h of listHandlers) h.event({ kind: 'upsert', session: agent }, 'a');
    });
    await settle(scheduler);
    counter.attach(screen.getByTestId('home-list'));

    await act(async () => { navigationRef.navigate('Chat', { machine: DEMO, sessionId: 'heavy-session', projectId: PROJECT }); });
    await settle(scheduler);
    const list = screen.getByTestId('transcript');
    await fireEvent(list, 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 375, height: 812 } } });
    await fireEvent(list, 'contentSizeChange', 375, 1700);
    await settle(scheduler);
    expect(screen.getByTestId('prompt-bubble').props.accessibilityLabel).toBe('Your messages, 88');
    const visible = jest.mocked(KeyboardController.isVisible).mockReturnValue(true);
    const events = jest.mocked(KeyboardEvents.addListener).mockClear();
    await act(async () => { fireGestureHandler<TapGesture>(getByGestureTestId('prompt-bubble tap')); });
    await presentSheets();
    expect(presentedSheets()).toHaveLength(1);
    expect(screen.getByRole('button', { name: /^Prompt 87:/ })).toBeOnTheScreen();
    expect(mockFreeze.value).toBe(false);
    await act(async () => closeSheet());
    visible.mockReturnValue(false);
    await act(async () => {
      for (const [event, listener] of events.mock.calls) if (event === 'keyboardDidHide') listener(KeyboardController.state());
    });
    expect(mockFreeze.value).toBe(false);

    await fireEvent(list, 'scrollBeginDrag');
    for (let step = 0; step < 5; step++) {
      await fireEvent(list, 'scroll', { nativeEvent: { contentOffset: { x: 0, y: 150 }, contentSize: { width: 375, height: 4000 + step * 800 }, layoutMeasurement: { width: 375, height: 812 } } });
      await act(async () => { jest.advanceTimersByTime(16); });
    }
    const mountedBeforeDrop = screen.queryAllByTestId(/^turn:/);
    for (let i = 0; i < mountedBeforeDrop.length; i++) {
      await fireEvent(mountedBeforeDrop[i]!, 'layout', { nativeEvent: { layout: { x: 0, y: i * 180, width: 339, height: 170 } } });
    }
    await act(async () => { jest.advanceTimersByTime(16); });

    counter.reset();
    for (let u = 0; u < 3; u++) {
      const updated: SessionRow = { ...agents[21]!, revision: 2 + u, updatedAt: agents[21]!.updatedAt + u * 1000 };
      await act(async () => {
        for (const h of listHandlers) h.event({ kind: 'upsert', session: updated }, `ag-${u}`);
        for (const h of watchingHandlers) h.event({ sessions: [...watched] }, `w-${u}`);
      });
      await act(async () => { jest.advanceTimersByTime(16); });
    }
    const agentCounts = counter.read().components;
    expect(agentCounts.TurnRow ?? 0).toBe(0);
    expect(agentCounts.UserTurn ?? 0).toBe(0);
    expect(agentCounts.AgentRowsView ?? 0).toBeLessThanOrEqual(3);

    const mountedTranscript = screen.getByTestId('transcript');
    scrollToSpy.mockClear();
    scrollToEndSpy.mockClear();
    stringifySpy.mockClear();
    await act(async () => {
      status = { kind: 'reconnecting', attempt: 1, lastError: { reason: 'unavailable', message: 'Network drop' }, nextRetryAt: null };
      for (const listener of statusListeners) listener(status);
    });
    await act(async () => { jest.advanceTimersByTime(CONNECTING_SHOWN_AFTER_MS); });

    const overlay = screen.getByTestId('banner-overlay');
    const pill = screen.getByTestId('banner-pill');
    expect(overlay.props.pointerEvents).toBe('box-none');
    expect(pill.props.pointerEvents).toBe('none');
    expect(within(pill).getByText('Reconnecting…')).toBeOnTheScreen();
    expect(screen.getByRole('button', { name: 'Session actions' })).toBeDisabled();
    expect(mockFreeze.value).toBe(false);
    expect(screen.getByTestId('transcript')).toBe(mountedTranscript);
    expect(scrollToSpy).not.toHaveBeenCalled();
    expect(scrollToEndSpy).not.toHaveBeenCalled();

    counter.reset();
    const rowsBeforePan = screen.queryAllByTestId(/^turn:/).length;
    await fireEvent(screen.getByTestId('transcript'), 'scrollBeginDrag');
    for (let frame = 0; frame < 6; frame++) {
      await fireEvent(screen.getByTestId('transcript'), 'scroll', { nativeEvent: { contentOffset: { x: 0, y: 1200 + frame * 120 }, contentSize: { width: 375, height: 10000 }, layoutMeasurement: { width: 375, height: 812 } } });
      await act(async () => { jest.advanceTimersByTime(16); });
    }
    expect(counter.read().commits).toBe(0);

    await fireEvent(screen.getByTestId('transcript'), 'scroll', { nativeEvent: { contentOffset: { x: 0, y: 120 }, contentSize: { width: 375, height: 10000 }, layoutMeasurement: { width: 375, height: 812 } } });
    await act(async () => { jest.advanceTimersByTime(16); });
    const rowsDuringDrag = screen.queryAllByTestId(/^turn:/).length;
    expect(rowsDuringDrag).toBeGreaterThan(rowsBeforePan);

    const midDragCopy = structuredClone(heavy);
    await act(async () => {
      for (const h of sessionHandlers) h.snapshot({ kind: 'snapshot', value: midDragCopy }, '2a');
    });
    await fireEvent(screen.getByTestId('transcript'), 'contentSizeChange', 375, 11200);
    await settle(scheduler);
    expect(screen.getByTestId('transcript')).toBe(mountedTranscript);
    expect(screen.queryAllByTestId(/^turn:/).length).toBe(rowsDuringDrag);
    expect(scrollToSpy).not.toHaveBeenCalled();
    expect(scrollToEndSpy).not.toHaveBeenCalled();

    await fireEvent(screen.getByTestId('transcript'), 'scrollEndDrag', { nativeEvent: { velocity: { y: 0 } } });
    expect(scrollToEndSpy).not.toHaveBeenCalled();
    expect(stringifySpy.mock.calls.some(call => typeof call[0] === 'object' && JSON.stringify(call[0]).includes('Line 179:'))).toBe(false);

    counter.reset();
    const equalCopy = structuredClone(heavy);
    await act(async () => {
      status = undefined;
      for (const listener of statusListeners) listener(source.status);
    });
    await act(async () => { jest.advanceTimersByTime(16); });
    await act(async () => {
      for (const h of sessionHandlers) h.snapshot({ kind: 'snapshot', value: equalCopy }, '2');
      for (const h of watchingHandlers) h.snapshot({ sessions: [...watched] }, '2');
    });
    await settle(scheduler);
    const sameReconnect = counter.read().components;
    expect(sameReconnect.TurnRow ?? 0).toBe(0);
    expect(sameReconnect.UserTurn ?? 0).toBe(0);
    expect(sameReconnect.AgentRowsView ?? 0).toBe(0);
    expect(screen.getByTestId('transcript')).toBe(mountedTranscript);
    expect(scrollToEndSpy).not.toHaveBeenCalled();
    expect(screen.getByRole('button', { name: 'Session actions' })).toBeEnabled();

    counter.reset();
    const nextCopy = structuredClone(heavy);
    nextCopy.revision = 2;
    nextCopy.updatedAt += 5000;
    nextCopy.session.blocks!.push(
      { id: 'u-88', role: 'user', text: 'After reconnect', startedAt: START + 88 * 60_000, turn: { runId: 'run-88', state: 'settled' } },
      { id: 'a-88', role: 'assistant', text: 'Reconnected reply.' },
    );
    await act(async () => {
      for (const h of sessionHandlers) h.snapshot({ kind: 'snapshot', value: nextCopy }, '3');
    });
    await settle(scheduler);
    const newTurnCounts = counter.read().components;
    expect(newTurnCounts.TurnRow ?? 0).toBeLessThanOrEqual(4);
    expect(newTurnCounts.AgentRowsView ?? 0).toBeLessThanOrEqual(3);
    expect(screen.getByTestId('transcript')).toBe(mountedTranscript);
    expect(scrollToEndSpy).not.toHaveBeenCalled();
  } finally {
    scrollToSpy.mockRestore();
    scrollToEndSpy.mockRestore();
    stringifySpy.mockRestore();
  }
});
