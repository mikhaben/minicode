import 'expo';
import '../app/runtime';
import { StyleSheet } from 'react-native';
import { act, fireEvent, screen, within } from '@testing-library/react-native';
import type { TestInstance } from 'test-renderer';
import { DEFAULT_APPEARANCE, deriveTheme } from '@minicode/theme';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { HostSession } from '@minicode/protocol';
import { CONNECTING_SHOWN_AFTER_MS, RECONNECT_GRACE_MS } from '../app/hostRuntime';
import { machineCaches } from '../data/clientRuntime';
import { loadPrefsSync } from '../data/prefs';
import { acquireSession, sessionState } from '../data/sessionStore';
import { disposeMachineData } from '../data/sourceData';
import { readTranscript, saveTranscript } from '../data/transcriptCache';
import { DEMO } from '../testing/chat';
import { launchChat, type ChatWorld } from '../testing/chatWorld';
import { fakeFileSystem } from '../testing/fakeFileSystem';
import { settle, showWholeTranscript } from '../testing/home';
import { swipeBack } from '../testing/navigation';
import { navigationRef } from '../app/AppNavigator';
import { BLUR_INTENSITY } from '../ui/BlurBand';

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

const PROMPT = 'Polish the session sidebar and explain the changes.';
const stored = (projectId: string, id: string): HostSession => ({
  app: 'minicode', projectId, revision: 1, status: 'idle', createdAt: 1, updatedAt: 1,
  session: { id, title: id, cwd: '/w', harness: 'claude', model: 'claude:opus-5-5', modelSettings: {}, runtimeMode: 'supervised', blocks: [] },
});
async function openRow(world: ChatWorld, title: string) {
  await fireEvent.press(screen.getByRole('button', { name: new RegExp(`^${title}, `) }));
  await settle(world.scheduler);
  await showWholeTranscript();
}
/** Reads a session live, then leaves it, which saves its copy once the app is idle. */
async function readLive(world: ChatWorld, title: string) {
  await openRow(world, title);
  await swipeBack();
  await settle(world.scheduler);
}
/** The app starts again without a network: memory is gone, the disk stays. */
async function restartUnreachable() {
  await screen.unmount();
  machineCaches.flush();
  disposeMachineData();
  return launchChat({}, { unreachable: true });
}

// Owner item 2 (2026-10-12), perf.md PC-12. Defects: a restart without a network leaves Home
// empty or a chat on "Loading conversation" forever; the saved copy accepts commands; the banner
// does not say how old the copy is; the copy is not resumed from its cursor; or it stays after the
// live session arrives.
test('after a restart without a network, Home and a chat read earlier show their saved copies read-only, until the live sync replaces them', async () => {
  const first = await launchChat();
  await readLive(first, 'Polish the session sidebar');
  const saved = readTranscript(DEMO, 'session-rich');
  expect(saved?.cursor).toBeDefined();
  const second = await restartUnreachable();
  await act(async () => { jest.advanceTimersByTime(CONNECTING_SHOWN_AFTER_MS); });
  expect(screen.getByLabelText('Connecting to Demo')).toBeOnTheScreen();
  await openRow(second, 'Polish the session sidebar');
  expect(screen.getByText(PROMPT)).toBeOnTheScreen();
  expect(sessionState(DEMO, 'session-rich')).toMatchObject({ kind: 'error', savedAt: saved!.savedAt });
  expect(screen.queryByText(/^Conversation unavailable/)).not.toBeOnTheScreen();
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Queued from a saved copy');
  expect(screen.getByRole('button', { name: 'Send' })).toBeEnabled();
  await act(async () => { jest.advanceTimersByTime(RECONNECT_GRACE_MS); });
  expect(screen.getByLabelText('Demo is offline. Last updated just now')).toBeOnTheScreen();
  expect(second.called('sessions.send')).toEqual([]);
  await act(async () => { second.online(); });
  await settle(second.scheduler);
  expect(second.subscribes.some(entry => entry.topic === 'session' && entry.options?.cursor === saved!.cursor)).toBe(true);
  expect(sessionState(DEMO, 'session-rich').kind).toBe('ready');
  expect(screen.queryByLabelText(/^Demo is offline/)).not.toBeOnTheScreen();
  expect(screen.getByText(PROMPT)).toBeOnTheScreen();
});

// Defects: a session deleted or archived while the phone watched keeps its copy, so a restart
// offline brings it back; a copy queued for saving outlives the delete.
test('a session deleted or archived while the phone watched loses its saved copy', async () => {
  const world = await launchChat();
  await readLive(world, 'Polish the session sidebar');
  await world.openChat('session-3');
  await swipeBack();
  await settle(world.scheduler);
  expect([!!readTranscript(DEMO, 'session-rich'), !!readTranscript(DEMO, 'session-3')]).toEqual([true, true]);
  await act(async () => { await world.source.call('sessions.delete', { projectId: 'project-minicode', sessionId: 'session-rich' }); });
  await act(async () => { await world.source.call('sessions.update', { projectId: 'project-minicode', sessionId: 'session-3', archived: true }); });
  await settle(world.scheduler);
  expect([readTranscript(DEMO, 'session-rich'), readTranscript(DEMO, 'session-3')]).toEqual([undefined, undefined]);
});

// Defect: a copy of a session whose live list no longer has it (deleted while this phone was
// away) opens offline after the list said so.
test('a fresh session list forgets copies of sessions it no longer has', async () => {
  saveTranscript(DEMO, { session: stored('project-minicode', 'gone-elsewhere') }, 1);
  expect(readTranscript(DEMO, 'gone-elsewhere')).toBeDefined();
  await launchChat();
  expect(readTranscript(DEMO, 'gone-elsewhere')).toBeUndefined();
});

// Owner item 2. Defects: a machine this iPhone no longer pairs with keeps its sessions, chats or
// images on the phone, or clearing it deletes another machine's.
test("forgetting a machine deletes its home snapshot, saved transcripts and images, and nothing of another machine's", async () => {
  const world = await launchChat();
  await readLive(world, 'Polish the session sidebar');
  saveTranscript('other-machine', { session: stored('p', 'kept') }, 1);
  machineCaches.flush();
  const before = fakeFileSystem.files();
  expect(before.some(uri => uri.includes('/lists/'))).toBe(true);
  expect(before.some(uri => uri.includes('/blobs/'))).toBe(true);
  await act(async () => disposeMachineData(DEMO));
  const after = fakeFileSystem.files();
  expect(after.filter(uri => uri.includes('/lists/'))).toEqual([]);
  expect(after.filter(uri => uri.includes('/blobs/'))).toEqual([]);
  expect(readTranscript(DEMO, 'session-rich')).toBeUndefined();
  expect(readTranscript('other-machine', 'kept')).toBeDefined();
});

test('while its machine reconnects the composer stays editable and Send queues, past the grace too; a machine that needs the user gets the offline composer', async () => {
  const world = await launchChat();
  await openRow(world, 'Polish the session sidebar');
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Keep going');
  await act(async () => { world.drop(); });
  const field = () => screen.getByLabelText('Message');
  expect(field().props.editable).toBe(true);
  expect(field().props.placeholder).not.toBe('Offline. Your draft stays here.');
  expect(screen.getByRole('button', { name: 'Send' })).toBeEnabled();
  await act(async () => { jest.advanceTimersByTime(RECONNECT_GRACE_MS); });
  expect(field().props.editable).toBe(true);
  expect(screen.getByRole('button', { name: 'Send' })).toBeEnabled();
  await act(async () => { world.offline(); });
  expect(field().props.editable).toBe(false);
  expect(field().props.placeholder).toBe('Offline. Your draft stays here.');
  expect(field()).toHaveDisplayValue('Keep going');
  await act(async () => { world.online(); });
  await settle(world.scheduler);
  expect(screen.getByRole('button', { name: 'Send' })).toBeEnabled();
});

test('an offline send appears once when the chat reopens after compaction and queue drain', async () => {
  const id = 'session-2', project = 'project-minicode', prompt = 'Continue after compaction';
  const base = stored(project, id);
  let value = base;
  const world = await launchChat({ [id]: () => value });
  const call = world.source.call;
  world.source.call = (async (method, params, options) => {
    if (method !== 'sessions.send') return call(method, params, options);
    value = { ...base, revision: 5, session: { ...base.session, blocks: [
      { role: 'user', id: 'compact', text: '/compact', compaction: { origin: 'automatic' }, turn: { runId: 'compact-run', state: 'settled' } },
      { role: 'user', id: 'drained-command', text: prompt, turn: { runId: 'follow-up-run', state: 'settled' } },
    ] } };
    return { commandId: options?.commandId, sessionId: id, revision: 4 };
  }) as typeof call;
  await world.openChat(id);
  await act(async () => { world.drop(); });
  await fireEvent.changeText(screen.getByLabelText('Message'), prompt);
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await swipeBack();
  await act(async () => { world.reconnect(); });
  await settle(world.scheduler);
  expect(world.called('sessions.send')).toHaveLength(1);
  await world.openChat(id);
  const transcript = within(screen.getByTestId('transcript'));
  expect(transcript.getByText('Conversation compacted')).toBeOnTheScreen();
  expect(transcript.getAllByText(prompt)).toHaveLength(1);
});

test('a chat reopened from its kept copy while its machine reconnects shows no conversation failure, leaves the machine to the connection card, and goes live when it answers', async () => {
  const world = await launchChat();
  await readLive(world, 'Polish the session sidebar');
  await act(async () => { world.drop(); });
  await openRow(world, 'Polish the session sidebar');
  expect(screen.getByText(PROMPT)).toBeOnTheScreen();
  expect(sessionState(DEMO, 'session-rich')).toMatchObject({ kind: 'error', previous: { session: { id: 'session-rich' } } });
  expect(sessionState(DEMO, 'session-rich').savedAt).toBeUndefined();
  expect(screen.queryByText(/Conversation unavailable/)).not.toBeOnTheScreen();
  expect(screen.queryByTestId('session-unavailable')).not.toBeOnTheScreen();
  await act(async () => { jest.advanceTimersByTime(RECONNECT_GRACE_MS); });
  expect(screen.getByLabelText(/^Demo is offline/)).toBeOnTheScreen();
  expect(screen.queryByText(/Conversation unavailable/)).not.toBeOnTheScreen();
  await act(async () => { world.online(); });
  await settle(world.scheduler);
  expect(sessionState(DEMO, 'session-rich').kind).toBe('ready');
  expect(screen.getByText(PROMPT)).toBeOnTheScreen();
});

/** The fills drawn inside `node`, and whether it holds the bands' blur. */
function surface(node: TestInstance) {
  const fills: string[] = [];
  const edges: string[] = [];
  let blur = false;
  const walk = (item: TestInstance | string) => {
    if (typeof item === 'string') return;
    if (item.props.tint === 'dark' && item.props.intensity === BLUR_INTENSITY) blur = true;
    const fill = StyleSheet.flatten(item.props.style)?.backgroundColor;
    if (typeof fill === 'string') fills.push(fill);
    const edge = StyleSheet.flatten(item.props.style)?.borderColor;
    if (typeof edge === 'string') edges.push(edge);
    item.children.forEach(walk);
  };
  walk(node);
  return { blur, fills, edges };
}

test('in the chat the connection pill and card float below the header over the transcript', async () => {
  const theme = deriveTheme(DEFAULT_APPEARANCE);
  const world = await launchChat();
  await openRow(world, 'Polish the session sidebar');
  await act(async () => { world.drop(); });
  await act(async () => { jest.advanceTimersByTime(CONNECTING_SHOWN_AFTER_MS); });
  expect(screen.queryByTestId('banner-slot')).toBeNull();
  const overlay = screen.getByTestId('banner-overlay');
  expect(StyleSheet.flatten(overlay.props.style)).toMatchObject({ position: 'absolute' });
  const card = (label: string | RegExp) => within(overlay).getByLabelText(label).parent!.parent!;
  const reconnecting = surface(within(overlay).getByLabelText('Reconnecting to Demo'));
  expect(reconnecting.blur).toBe(true);
  expect(reconnecting.fills).toContain(theme.surfaceModal);
  await act(async () => { jest.advanceTimersByTime(RECONNECT_GRACE_MS); });
  const offline = surface(card(/^Demo is offline/));
  expect(offline.blur).toBe(true);
  expect(offline.fills).toContain(theme.surfaceModal);
  expect(offline.edges).toContain(theme.needsLine);
});

// Review H1. Defects: a session deleted while its chat is open (the chat menu's Delete goes back right
// after) is saved again when the chat closes, so it takes an offline slot and paints after a restart.
test('a session deleted while its chat is open is not saved when the chat closes', async () => {
  const world = await launchChat();
  await world.openChat('session-3');
  await act(async () => { await world.source.call('sessions.delete', { projectId: 'project-minicode', sessionId: 'session-3' }); });
  await settle(world.scheduler);
  expect(sessionState(DEMO, 'session-3')).toMatchObject({ kind: 'error', message: 'Conversation unavailable: the machine can’t find it' });
  await swipeBack();
  await settle(world.scheduler);
  await act(async () => { jest.runOnlyPendingTimers(); });
  expect(readTranscript(DEMO, 'session-3')).toBeUndefined();
  // A restart keeps the disk and nothing else: the chat finds no copy to paint.
  await act(async () => disposeMachineData());
  const release = acquireSession(DEMO, 'session-3');
  expect(sessionState(DEMO, 'session-3')).toEqual({ kind: 'loading' });
  release();
});

// Review H1, archive variant. The chat menu's Archive goes back once `sessions.update` answers, which
// can be before the chat's own topic shows the session archived; the list says so first. Defect: the
// chat's last, unarchived state is saved as it closes, so the archived session comes back offline.
test('a session archived from its open chat, before its topic says so, is not saved when the chat closes', async () => {
  // The chat's topic is served by the test and never hears of the archive; the list, from the mock, does.
  const twinScheduler = createManualScheduler();
  const twin = createMockHost({ scenario: 'demo', scheduler: twinScheduler });
  let copy: HostSession | undefined;
  twin.subscribe('session', { sessionId: 'session-3' }, { snapshot: sync => { if (sync.kind === 'snapshot') copy = sync.value; }, event() {} });
  await act(async () => { for (let step = 0; step < 4; step++) { twinScheduler.advance(0); await Promise.resolve(); } });
  expect(copy?.archived).toBeFalsy();
  const world = await launchChat({ 'session-3': () => copy! });
  await world.openChat('session-3');
  expect(sessionState(DEMO, 'session-3').kind).toBe('ready');
  await act(async () => { await world.source.call('sessions.update', { projectId: 'project-minicode', sessionId: 'session-3', archived: true }); });
  await settle(world.scheduler);
  expect(sessionState(DEMO, 'session-3')).toMatchObject({ kind: 'ready', data: { archived: false } });
  await swipeBack();
  await settle(world.scheduler);
  await act(async () => { jest.runOnlyPendingTimers(); });
  expect(readTranscript(DEMO, 'session-3')).toBeUndefined();
});

// Review L2 in the chat. Defect: a copy saved while a turn ran opens offline with that turn still
// working: the work row (or the detailed ticker) and the coin runner over a copy hours old.
test('a chat saved mid-turn opens offline without a working turn', async () => {
  const first = await launchChat();
  await readLive(first, 'Polish the session sidebar');
  const saved = readTranscript(DEMO, 'session-rich')!;
  const live = saved.session;
  const working: HostSession = { ...live, status: 'running', session: { ...live.session, busy: true, blocks: [...live.session.blocks!,
    { id: 'go', role: 'user', text: 'Keep going', turn: { runId: 'run-live', state: 'running' } },
    { id: 'going', role: 'assistant', text: 'Working on it', streaming: true },
  ] } };
  saveTranscript(DEMO, { session: { ...working, revision: live.revision + 1 }, ...(saved.cursor === undefined ? {} : { cursor: saved.cursor }) }, Date.now());
  const second = await restartUnreachable();
  await act(async () => { navigationRef.navigate('Chat', { machine: DEMO, sessionId: 'session-rich', projectId: 'project-minicode' }); });
  await settle(second.scheduler);
  await showWholeTranscript();
  expect(screen.getByText('Working on it')).toBeOnTheScreen();
  expect(screen.queryByTestId('work-row')).not.toBeOnTheScreen();
  expect(sessionState(DEMO, 'session-rich')).toMatchObject({ kind: 'error', previous: { status: 'idle', session: { busy: false } } });
});

test('saved lists drawn at a cold start prove no session gone, so they never forget a saved transcript they do not name', async () => {
  saveTranscript(DEMO, { session: stored('project-minicode', 'not-in-saved-list') }, 1);
  machineCaches.lists.write(DEMO, { savedAt: 1, projects: [{ id: 'project-minicode', name: 'minicode', cwd: '/w' }], lists: { 'project-minicode': { summaries: [{ id: 'listed', projectId: 'project-minicode', title: 'Listed', cwd: '/w', harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised', status: 'idle', revision: 1, createdAt: 1, updatedAt: 1 }], pinned: [] } } });
  machineCaches.flush(); machineCaches.dropMemory();
  await launchChat({}, { unreachable: true });
  expect(readTranscript(DEMO, 'not-in-saved-list')).toBeDefined();
});
