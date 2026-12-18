import 'expo';
import '../../app/runtime';
import { act, renderHook } from '@testing-library/react-native';
import type { HostDataSource } from '@minicode/host';
import { formatSessionTitle, HARNESS_LABEL } from '@minicode/core';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { toast } from '../../ui/Toast';
import { settle } from '../../testing/home';
import { removeMessageNote, saveMessageNote, type MessageNoteSession } from './saveMessageNote';
import { useNoteSources } from './useNoteSources';
import { refreshNotes, useNotesFeed } from './feed';
import { serveDemo } from '../../testing/machines';


jest.mock('../../ui/Toast', () => ({ toast: jest.fn() }));

const MACHINE = 'mock-local';
const session: MessageNoteSession = { id: 'session-a', title: formatSessionTitle('claude', 'Fix the auth bug'), harness: 'claude', cwd: '/Users/demo/code/minicode', projectId: 'project-minicode' };

function start() {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  serveDemo(source);
  const sources = (sessionId = 'session-a') => renderHook(() => useNoteSources(MACHINE, sessionId));
  return { scheduler, source, sources };
}
/** Runs `work` while the manual scheduler answers the host, and resolves with its result. */
async function answered<T>(scheduler: ReturnType<typeof createManualScheduler>, work: Promise<T>): Promise<T> {
  await settle(scheduler);
  return work;
}
const shown = () => (toast as jest.Mock).mock.calls.map(([call]: [{ text: string }]) => call.text);

beforeEach(() => { jest.useFakeTimers(); (toast as jest.Mock).mockClear(); });
afterEach(() => { jest.runOnlyPendingTimers(); jest.useRealTimers(); });

// D10, task 5.1. Defects: no refetch on notes.revision (a note another client saved never shows), or another session's note in the map.
test('useNoteSources follows a note another client saves from this session, and ignores other sessions', async () => {
  const { scheduler, source, sources } = start();
  const { result } = await sources();
  await settle(scheduler);
  expect(result.current.size).toBe(0);
  await act(async () => {
    await source.call('notes.upsert', { note: { id: 'mine', title: 'Mine', body: 'x', sourceSessionId: 'session-a', sourceBlockId: 'block-1' } });
    await source.call('notes.upsert', { note: { id: 'other', title: 'Other', body: 'y', sourceSessionId: 'session-b', sourceBlockId: 'block-9' } });
  });
  await settle(scheduler);
  expect([...result.current]).toEqual([['block-1', 'mine']]);
  await act(async () => { await source.call('notes.delete', { id: 'mine' }); });
  await settle(scheduler);
  expect(result.current.size).toBe(0);
});

test('an ended notes subscription is visible and Retry resumes cross-client changes', async () => {
  const { scheduler, source } = start();
  let refused = true;
  serveDemo(Object.assign(Object.create(source), {
    subscribe: ((topic, params, handlers, options) => {
      if (topic !== 'notes.revision' || !refused) return source.subscribe(topic, params, handlers, options);
      const cancel = scheduler.setTimeout(() => handlers.end?.('environment_offline'), 0);
      return { close: cancel, restart() {}, input() {} };
    }) as HostDataSource['subscribe'],
  }));
  const { result } = await renderHook(() => useNotesFeed(MACHINE));
  await settle(scheduler);
  expect(result.current.error).toBe('Notes unavailable: the machine is offline');
  refused = false;
  await answered(scheduler, refreshNotes(MACHINE));
  await act(async () => { await source.call('notes.upsert', { note: { id: 'later', title: 'Saved elsewhere', body: '' } }); });
  await settle(scheduler);
  expect(result.current.error).toBeUndefined();
  expect(result.current.notes).toContainEqual(expect.objectContaining({ id: 'later' }));
});

// D29, root D20. Defect: a machine's notes feed stays stale after the machine reconnects, so the
// list and the chat's note toggles stop following other clients.
test("a machine's notes keep following other clients after the machine reconnects", async () => {
  const { scheduler, source } = start();
  serveDemo(source);
  const list = await renderHook(() => useNotesFeed(MACHINE));
  const toggles = await renderHook(() => useNoteSources(MACHINE, 'session-a'));
  await settle(scheduler);
  expect(list.result.current.loaded).toBe(true);
  await act(async () => { source.simulateReconnect(); });
  await settle(scheduler);
  await act(async () => { await source.call('notes.upsert', { note: { id: 'later-on', title: 'Saved on the desktop', body: '', sourceSessionId: 'session-a', sourceBlockId: 'block-4' } }); });
  await settle(scheduler);
  expect(list.result.current.error).toBeUndefined();
  expect(list.result.current.notes).toContainEqual(expect.objectContaining({ id: 'later-on' }));
  expect(toggles.result.current.get('block-4')).toBe('later-on');
  await list.unmount(); await toggles.unmount();
});

// D78, D10. Defects: the title rule (New session falls back to the text), the source fields, or the project scope missing from the write.
test('saveMessageNote then removeMessageNote round-trips through the sources map', async () => {
  const { scheduler, source, sources } = start();
  const { result } = await sources();
  await settle(scheduler);
  const noteId = await answered(scheduler, saveMessageNote({ machineKey: MACHINE, session, blockId: 'block-1', text: 'The fix is in `tickets.rs`.' }));
  await settle(scheduler);
  expect(noteId).toEqual(expect.stringMatching(/^[0-9a-f-]{36}$/));
  expect(await source.call('notes.list', {})).toContainEqual(expect.objectContaining({
    id: noteId, title: 'Fix the auth bug', body: 'The fix is in `tickets.rs`.', sourceSessionId: 'session-a', sourceBlockId: 'block-1',
    sourceCwd: '/Users/demo/code/minicode', scope: { kind: 'project', projectId: 'project-minicode' },
  }));
  expect(result.current.get('block-1')).toBe(noteId);
  expect(shown()).toEqual(['Saved to notes']);

  expect(await answered(scheduler, removeMessageNote({ machineKey: MACHINE, noteId: noteId! }))).toBe(true);
  await settle(scheduler);
  expect(result.current.size).toBe(0);
  expect(await source.call('notes.list', {})).not.toContainEqual(expect.objectContaining({ id: noteId }));
  expect(shown()).toEqual(['Saved to notes', 'Removed from notes']);
});

// Task 5.1: a session still called by its harness has no title worth a note title. Defect: "New session" or the harness name as the note's title.
test('a session without a title gives the note the first heading of the text', async () => {
  const { scheduler, source } = start();
  const noteId = await answered(scheduler, saveMessageNote({ machineKey: MACHINE, session: { ...session, title: HARNESS_LABEL.claude }, blockId: 'block-2', text: '# Auth plan\n\nRotate the keys.' }));
  expect(await source.call('notes.list', {})).toContainEqual(expect.objectContaining({ id: noteId, title: 'Auth plan' }));
});

// D10 note_source_taken. Defects: the conflict shown as an error, a second note for the message, or an id that is not the existing note's.
test('a message another client saved first resolves to that note', async () => {
  const { scheduler, source, sources } = start();
  await source.call('notes.upsert', { note: { id: 'theirs', title: 'Theirs', body: 'z', sourceSessionId: 'session-a', sourceBlockId: 'block-1' } });
  const { result } = await sources();
  const noteId = await answered(scheduler, saveMessageNote({ machineKey: MACHINE, session, blockId: 'block-1', text: 'Mine' }));
  await settle(scheduler);
  expect(noteId).toBe('theirs');
  expect((await source.call('notes.list', { sourceSessionId: 'session-a' })).map(item => item.id)).toEqual(['theirs']);
  expect(result.current.get('block-1')).toBe('theirs');
  expect(shown()).toEqual(['Saved to notes']);
});

// D10 unknown_project. Defect: a refused save that throws into the chat or hides the backend's message.
test('a refused save shows the backend message and resolves undefined', async () => {
  const { scheduler, source } = start();
  const noteId = await answered(scheduler, saveMessageNote({ machineKey: MACHINE, session: { ...session, projectId: 'project-ghost' }, blockId: 'block-3', text: 'Lost' }));
  expect(noteId).toBeUndefined();
  expect(shown()).toEqual(['no project project-ghost on this machine']);
  expect(await source.call('notes.list', {})).toHaveLength(2);
});
