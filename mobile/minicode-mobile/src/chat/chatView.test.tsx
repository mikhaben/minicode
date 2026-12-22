import 'expo';
import '../app/runtime';
import { act, screen } from '@testing-library/react-native';
import { isKnownBlock, type HostSession } from '@minicode/protocol';
import { navigationRef } from '../app/AppNavigator';
import { retained } from '../app/types';
import { loadPrefsSync } from '../data/prefs';
import { sessionState } from '../data/sessionStore';
import { disposeMachineData } from '../data/sourceData';
import { readTranscript } from '../data/transcriptCache';
import { DEMO } from '../testing/chat';
import { launchChat, type ChatWorld } from '../testing/chatWorld';
import { settle, showWholeTranscript } from '../testing/home';
import { swipeBack } from '../testing/navigation';

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

/** Tool calls carrying what the chat view leaves out: their output, or a `detail` without an approval. */
function stripped(session: HostSession | undefined): string[] {
  return (session?.session.blocks ?? []).filter(isKnownBlock).flatMap(block =>
    block.role === 'tool' && ((block.detail != null && !block.approval) || block.preview?.lines || block.preview?.output) ? [block.id] : []);
}
type Recorded = Pick<ChatWorld, 'subscribes' | 'open'>;
/** The `session` subscriptions' params and options, oldest first. */
const sessionSubscribes = (world: Recorded) => world.subscribes.filter(entry => entry.topic === 'session');
async function openChat(world: { scheduler: ChatWorld['scheduler'] }, sessionId: string) {
  await act(async () => { navigationRef.navigate('Chat', { machine: DEMO, sessionId, projectId: 'project-minicode' }); });
  await settle(world.scheduler);
  await showWholeTranscript();
}
// L1 (backend 7dbc4352). Defects: Chat asks for the full view from a daemon that serves the chat
// view, or holds tool output it never shows, at the snapshot or in a streamed delta.
test('Chat asks for the chat view and never holds what it leaves out, through the snapshot and a streamed turn', async () => {
  const world = await launchChat();
  await openChat(world, 'session-rich');
  expect(sessionSubscribes(world).at(-1)?.params).toEqual({ sessionId: 'session-rich', view: 'chat', window: { turns: 20 } });
  expect(stripped(retained(sessionState(DEMO, 'session-rich')))).toEqual([]);
  expect(screen.queryByText('All checks passed.')).not.toBeOnTheScreen();
  await swipeBack();
  await openChat(world, 'session-3');
  await act(async () => { await world.source.call('sessions.send', { sessionId: 'session-3', text: 'Look again' }); });
  for (let step = 0; step < 3; step++) await settle(world.scheduler, 120);
  const held = retained(sessionState(DEMO, 'session-3'));
  expect(held?.session.blocks?.filter(isKnownBlock).some(block => block.role === 'tool' && block.kind === 'read')).toBe(true);
  expect(stripped(held)).toEqual([]);
});

// D98 with L1. Defect: the offline copy holds the full view, tool output Chat never shows.
test('the offline copy holds the chat view', async () => {
  const first = await launchChat();
  await openChat(first, 'session-rich');
  await swipeBack();
  await settle(first.scheduler);
  const saved = readTranscript(DEMO, 'session-rich');
  expect(saved).toBeDefined();
  expect(stripped(saved?.session)).toEqual([]);
});

