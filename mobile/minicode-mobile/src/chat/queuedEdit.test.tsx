import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import { AppState, type AppStateStatus } from 'react-native';
import { HostError, type HostDataSource } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { disposeMachineData } from '../data/sourceData';
import { updatePrefs } from '../data/prefs';
import { useClientCommands } from '../app/ClientContext';
import { draftKey, type ClientCommands } from '../data/commands';
import type { QueuedEditProps } from '../sheets/QueuedEditSheet';
import { ChatHarness, DEMO, openSession } from '../testing/chat';
import { counted, settle } from '../testing/home';
import { serveDemo } from '../testing/machines';
import { Composer, type ComposerSheets } from './Composer';
import { patchQueuedEdit, queuedEditDraftKey, queuedEditOf, setQueuedEdit, type QueuedEditResult } from './queuedEdits';

const notes = { name: 'notes.md', mimeType: 'text/markdown', kind: 'file', size: 7, path: '/repo/notes.md' } as const;
const shot = { name: 'shot.png', mimeType: 'image/png', kind: 'image', size: 4, path: '/repo/shot.png' } as const;

const currentState = Object.getOwnPropertyDescriptor(AppState, 'currentState')!;
beforeEach(() => {
  jest.useFakeTimers(); updatePrefs({ undoSend: false });
  Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true, writable: true });
});
afterEach(() => {
  setQueuedEdit(DEMO, 'session-2', undefined);
  disposeMachineData(); updatePrefs({ followUp: 'steer' }); jest.runOnlyPendingTimers(); jest.useRealTimers();
  Object.defineProperty(AppState, 'currentState', currentState);
});

/**
 * The edit sheet's stand-in, as the real one behaves: `decide` puts a decision back and the sheet
 * closes with it only once that went through; `type` changes the edit first; `swipe` closes it
 * without a decision; `stay` leaves it open, without a decision or after a refused one; `wait`
 * holds it open until it settles.
 */
type Sheet = { type?: string; decide?: QueuedEditResult; swipe?: boolean; stay?: boolean; wait?: Promise<void> };
/**
 * `session-2` running with two of the user's messages queued behind its turn: q1 "First queued"
 * and q2 "Fix the header" with notes.md and shot.png. The actions sheet answers Edit; each
 * queued-edit sheet takes the next of `sheets`. `fail` makes the next call of a method throw;
 * `lost` lets the next call of a method reach the machine and loses its answer; `gate` holds the
 * next call of a method until its promise settles.
 */
async function queued(sheets: Sheet[], draft = 'My own draft') {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  const commands: { method: string; commandId?: string }[] = [];
  const fail = new Map<string, HostError>();
  const lost = new Set<string>();
  const gate = new Map<string, Promise<void>>();
  const call = ((method, params, options) => {
    commands.push({ method, ...(options?.commandId ? { commandId: options.commandId } : {}) });
    const error = fail.get(method);
    if (error) { fail.delete(method); return Promise.reject(error); }
    if (lost.delete(method)) return source.call(method, params, options).then(() => Promise.reject(new HostError('The connection dropped before the answer', { uncertain: true })));
    const held = gate.get(method);
    if (held) { gate.delete(method); return held.then(() => source.call(method, params, options)); }
    return source.call(method, params, options);
  }) as HostDataSource['call'];
  const recorded = counted(source, call);
  serveDemo(recorded.host);
  await source.call('sessions.send', { sessionId: 'session-2', text: 'Start working' });
  await source.call('sessions.queue', { sessionId: 'session-2', text: 'First queued', followUp: 'queue' }, { commandId: 'q1' });
  await source.call('sessions.queue', { sessionId: 'session-2', text: 'Fix the header', attachments: [notes, shot], followUp: 'queue' }, { commandId: 'q2' });
  const opened: [string, unknown][] = [];
  const composerSheets: ComposerSheets = {
    model: () => {}, effort: () => {}, access: async () => undefined, objective: () => {},
    open: (async (kind: string, props: QueuedEditProps) => {
      opened.push([kind, props]);
      if (kind === 'queued-message') return 'edit';
      const sheet = sheets.shift() ?? { swipe: true };
      if (sheet.type !== undefined) patchQueuedEdit(props.machineKey, props.sessionId, props.queueId, edit => ({ ...edit, text: sheet.type! }));
      await sheet.wait;
      if (sheet.swipe) return undefined;
      if (sheet.decide && await props.decide(sheet.decide)) return sheet.decide;
      return sheet.stay ? new Promise(() => {}) : undefined;
    }) as ComposerSheets['open'],
  };
  const session = openSession('session-2');
  let client!: ClientCommands;
  function Client() { client = useClientCommands(); return null; }
  const chat = (editing: boolean) => <ChatHarness sessionId="session-2"><Client /><Composer editing={editing} onEditDone={() => {}} onAccepted={() => {}} sheets={composerSheets} /></ChatHarness>;
  await render(chat(false));
  await settle(scheduler);
  await fireEvent.changeText(screen.getByLabelText('Message'), draft);
  /** Edit on the last turn, as the chat screen does it: its text recalled into the draft, then the composer told. */
  const editLast = async (text: string) => {
    await act(async () => {
      client.recall(draftKey(DEMO, { sessionId: 'session-2' }), text, []);
      screen.rerender(chat(true));
    });
    await settle(scheduler);
  };
  return { scheduler, source, opened, session, commands, fail, lost, gate, client, editLast, ...recorded };
}
async function editQ2(scheduler: ReturnType<typeof createManualScheduler>) {
  await fireEvent.press(screen.getByRole('button', { name: 'Fix the header, actions' }));
  await settle(scheduler);
}
const q2 = { sessionId: 'session-2', queueId: 'q2' };
/** q2 as the edit began: what every save and removal names as the message it started from (backend D275). */
// The mock daemon stamps the sending connection's kind on stored files (backend D359), so the baseline a save sends back carries it.
const stamped = <T extends object>(file: T) => ({ ...file, origin: { kind: 'desktop' as const } });
const started = { text: 'Fix the header', attachments: [stamped(notes), stamped(shot)] };
function deferred() {
  let resolve!: () => void;
  const promise = new Promise<void>(done => { resolve = done; });
  return { promise, resolve };
}
const refusal = (reason: string, message: string) => new HostError(message, { wire: { code: 'forbidden', message, retryable: false, uncertain: false, reason } });

// Defects: Edit takes over the field (its draft lost), leaves the message unheld, or opens its
// sheet on anything but this message.
test('Edit holds the message and opens it in its sheet, leaving the field alone', async () => {
  const { scheduler, called, opened, session } = await queued([{ swipe: true }]);
  await editQ2(scheduler);
  expect(opened[1]).toEqual(['queued-edit', expect.objectContaining({ machineKey: DEMO, sessionId: 'session-2', queueId: 'q2', decide: expect.any(Function) })]);
  expect(called('sessions.queue.hold').map(call => call.params)).toEqual([q2]);
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('My own draft');
  session.release();
});

// Defects (H1): Save sends a new message, keeps the hold, or releases before the machine took
// the update.
test('Save puts the edit back on the message, then releases it', async () => {
  const { scheduler, called, commands, session } = await queued([{ decide: { action: 'save', text: 'Fix the header at 390px', attachments: [shot] } }]);
  await editQ2(scheduler);
  expect(called('sessions.queue.update').map(call => call.params)).toEqual([{ ...q2, text: 'Fix the header at 390px', attachments: [shot], expected: started }]);
  expect(called('sessions.queue.release').map(call => call.params)).toEqual([q2]);
  expect(commands.map(entry => entry.method).filter(method => method.startsWith('sessions.queue.'))).toEqual(['sessions.queue.hold', 'sessions.queue.update', 'sessions.queue.release']);
  expect(called('sessions.queue')).toHaveLength(0);
  expect(screen.getByText('Fix the header at 390px')).toBeOnTheScreen();
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('My own draft');
  expect(queuedEditOf(DEMO, 'session-2')).toBeUndefined();
  session.release();
});

// Defects (H1): a refused update releases the message anyway, which then goes unchanged, or the
// edit is lost with the sheet.
test('a refused save keeps the edit and its hold, and says why', async () => {
  const { scheduler, called, fail, session } = await queued([{ type: 'Fix the header first', decide: { action: 'save', text: 'Fix the header first' }, stay: true }]);
  fail.set('sessions.queue.update', refusal('attachment_unavailable', 'The attachment is no longer available'));
  await editQ2(scheduler);
  expect(called('sessions.queue.release')).toHaveLength(0);
  expect(queuedEditOf(DEMO, 'session-2')).toMatchObject({ queueId: 'q2', text: 'Fix the header first', saving: false, error: 'The attachment is no longer available' });
  expect(screen.getByText('Not saved')).toBeOnTheScreen();
  session.release();
});

// Defect (H1): saving again after an uncertain answer, here as its sheet is closed, sends the
// update under a new command, so the machine applies an edit it may already have.
test('saving again after an uncertain answer repeats the same command', async () => {
  const { scheduler, commands, fail, session } = await queued([{ type: 'Fix the header first', decide: { action: 'save', text: 'Fix the header first' } }]);
  fail.set('sessions.queue.update', new HostError('The connection dropped before the answer', { uncertain: true }));
  await editQ2(scheduler);
  const updates = commands.filter(entry => entry.method === 'sessions.queue.update');
  expect(updates).toHaveLength(2);
  expect(updates[1]!.commandId).toBe(updates[0]!.commandId);
  expect(queuedEditOf(DEMO, 'session-2')).toBeUndefined();
  session.release();
});

// Defects (R5-H1, R6-H1, R7-M1): saving again after the machine took the update and the release,
// whose answer was lost, asks for a hold first, which fails once the message left the queue, so a
// save that went through stays failed; it sends the update anew; or it, or the strip's Retry,
// repeats the old release, whose receipt gives back nothing, so a hold taken since stays.
test('a save whose release answer was lost ends with a new release, though the message left the queue', async () => {
  const save = { action: 'save', text: 'Fix the header at 390px' } as const;
  const { scheduler, source, opened, commands, lost, session } = await queued([{ decide: save, stay: true }]);
  lost.add('sessions.queue.release');
  await editQ2(scheduler);
  expect(queuedEditOf(DEMO, 'session-2')).toMatchObject({ queueId: 'q2', saving: false });
  // The strip says the release went unconfirmed, without a Retry that would repeat its old receipt.
  expect(screen.getByText(/Queued message release delivery not confirmed/)).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Retry original command' })).toBeNull();
  const first = commands.find(entry => entry.method === 'sessions.queue.release')!.commandId;
  // The message then leaves the queue (here another device removes it).
  await source.call('sessions.queue.remove', q2);
  await settle(scheduler);
  commands.length = 0;
  const decide = (opened[1]![1] as QueuedEditProps).decide;
  await act(async () => { expect(await decide(save)).toBe(true); });
  const sent = commands.filter(entry => entry.method.startsWith('sessions.queue.'));
  expect(sent).toEqual([{ method: 'sessions.queue.release', commandId: expect.any(String) }]);
  expect(sent[0]!.commandId).not.toBe(first);
  expect(queuedEditOf(DEMO, 'session-2')).toBeUndefined();
  session.release();
});

test('a save whose release answer was lost gives back the hold its edit took again, while the message stays queued', async () => {
  const save = { action: 'save', text: 'Fix the header at 390px' } as const;
  const updating = deferred();
  const { scheduler, opened, commands, lost, gate, session } = await queued([{ decide: save, stay: true }]);
  gate.set('sessions.queue.update', updating.promise);
  lost.add('sessions.queue.release');
  // The session shows the hold while the update is on its way.
  await editQ2(scheduler);
  await act(async () => { updating.resolve(); });
  await settle(scheduler);
  await settle(scheduler);
  // The release went through, so the session shows the hold gone and the edit holds the message again.
  const queueCommands = () => commands.filter(entry => entry.method.startsWith('sessions.queue.')).map(entry => entry.method);
  expect(queueCommands()).toEqual(['sessions.queue.hold', 'sessions.queue.update', 'sessions.queue.release', 'sessions.queue.hold']);
  const decide = (opened[1]![1] as QueuedEditProps).decide;
  await act(async () => { expect(await decide(save)).toBe(true); });
  expect(queueCommands().slice(4)).toEqual(['sessions.queue.release']);
  expect(queuedEditOf(DEMO, 'session-2')).toBeUndefined();
  session.release();
});

// Defects (R6-H1): an edit whose release the machine refused because this device holds nothing
// (another device holds the session's message) stays open for a release that can't come, or ends
// without saying why the queue still waits.
test('an edit whose release finds nothing of this device held ends, and the strip says why', async () => {
  const { scheduler, fail, session } = await queued([{ decide: { action: 'save', text: 'Fix the header at 390px' } }]);
  fail.set('sessions.queue.release', refusal('queue_held', 'Another client holds this queued message'));
  await editQ2(scheduler);
  expect(queuedEditOf(DEMO, 'session-2')).toBeUndefined();
  expect(screen.getByText('Another client holds this queued message')).toBeOnTheScreen();
  session.release();
});

// Defects (R2-M1): a release the machine refused ends the edit as if the message went back, so
// the queue waits for a message nobody edits.
test('a refused release keeps the edit with the reason, since the queue still waits for the message', async () => {
  const { scheduler, called, fail, session } = await queued([{ decide: { action: 'cancel' }, stay: true }]);
  fail.set('sessions.queue.release', new HostError('The session is stopping.', { wire: { code: 'unavailable', message: 'The session is stopping.', retryable: false, uncertain: false, reason: 'stopping' } }));
  await editQ2(scheduler);
  expect(called('sessions.queue.release')).toHaveLength(1);
  expect(queuedEditOf(DEMO, 'session-2')).toMatchObject({ queueId: 'q2', saving: false, error: 'The message is still held: The session is stopping. Cancel again to give it back.' });
  session.release();
});

// Defects (D275): a save the machine refused because another device changed the message ends the
// edit or releases the message, leaves the edit without the newer version, or a swipe then saves
// over it; after Keep mine the save still names the old version, so the machine refuses it again.
test('a save refused over a version another device saved shows that version, and Keep mine saves over it', async () => {
  const open = deferred();
  const { scheduler, source, called, session } = await queued([
    { type: 'Fix the header first', wait: open.promise, decide: { action: 'save', text: 'Fix the header first' } },
    { decide: { action: 'save', text: 'Fix the header first', attachments: [notes, shot] } },
  ]);
  await editQ2(scheduler);
  // Another device saves the message while this edit is open; the mock refuses as the daemon does.
  await source.call('sessions.queue.update', { ...q2, text: 'Fix the header on iPad', attachments: [shot] });
  await settle(scheduler);
  await act(async () => open.resolve());
  await settle(scheduler);
  expect(called('sessions.queue.update').map(call => call.params)).toEqual([{ ...q2, text: 'Fix the header first', expected: started }]);
  expect(called('sessions.queue.release')).toHaveLength(0);
  expect(queuedEditOf(DEMO, 'session-2')).toMatchObject({ text: 'Fix the header first', saving: false, conflict: { text: 'Fix the header on iPad', files: [shot] } });
  expect(screen.getByText('Changed on another device')).toBeOnTheScreen();
  // Keep mine, as the sheet's button does it.
  await act(async () => { patchQueuedEdit(DEMO, 'session-2', 'q2', edit => ({ ...edit, original: edit.conflict!, conflict: undefined })); });
  await fireEvent.press(screen.getByRole('button', { name: 'Fix the header first, open edit' }));
  await settle(scheduler);
  expect(called('sessions.queue.update').map(call => call.params)[1]).toEqual({ ...q2, text: 'Fix the header first', attachments: [notes, shot], expected: { text: 'Fix the header on iPad', attachments: [stamped(shot)] } });
  expect(queuedEditOf(DEMO, 'session-2')).toBeUndefined();
  session.release();
});

// Defects (R3-H4): a save asks for a second hold instead of waiting for the one under way, or it
// waits for the session to show a change that holding never makes, so the edit stays at Holding…
// with Save waiting on it.
test('a save waits for the hold being asked for, and goes once the machine answers it', async () => {
  const answer = deferred();
  const { scheduler, gate, called, session } = await queued([{ type: 'Fix the header first', swipe: true }]);
  gate.set('sessions.queue.hold', answer.promise);
  await editQ2(scheduler);
  expect(screen.getByText('Saving…')).toBeOnTheScreen();
  expect(called('sessions.queue.update')).toHaveLength(0);
  await act(async () => answer.resolve());
  await settle(scheduler);
  expect(called('sessions.queue.hold')).toHaveLength(1);
  expect(called('sessions.queue.update').map(call => call.params)).toEqual([{ ...q2, text: 'Fix the header first', expected: started }]);
  expect(called('sessions.queue.release').map(call => call.params)).toEqual([q2]);
  expect(queuedEditOf(DEMO, 'session-2')).toBeUndefined();
  session.release();
});

// Defect (R2-H2): a file picked for an edit that already ended lands on the next edit of the
// same message, which then saves it.
test('a file an ended edit picked late is none of the next edit of its message', async () => {
  const { scheduler, client, session } = await queued([{ stay: true }]);
  const key = queuedEditDraftKey(DEMO, 'session-2', 'q2');
  await act(async () => { client.addUpload(key, { id: 'late', name: 'plan.md', mimeType: 'text/markdown', size: 6, kind: 'file', state: 'uploading', progress: 0.5, uri: 'file:///plan.md' }, () => {}); });
  await editQ2(scheduler);
  expect(client.getSnapshot().drafts.get(key)?.attachments ?? []).toEqual([]);
  session.release();
});

// Defects: Cancel saves or keeps the hold.
test('Cancel gives the message back unchanged', async () => {
  const { scheduler, called, session } = await queued([{ decide: { action: 'cancel' } }]);
  await editQ2(scheduler);
  expect(called('sessions.queue.release').map(call => call.params)).toEqual([q2]);
  expect(called('sessions.queue.update')).toHaveLength(0);
  session.release();
});

// Defects: an emptied edit is saved as an empty message or kept, instead of removing it.
test('an emptied edit removes the message', async () => {
  const { scheduler, called, session } = await queued([{ decide: { action: 'remove' } }]);
  await editQ2(scheduler);
  expect(called('sessions.queue.remove').map(call => call.params)).toEqual([{ ...q2, expected: started }]);
  expect(called('sessions.queue.update')).toHaveLength(0);
  session.release();
});

// Defects (H2): a sheet swiped away loses the edit or leaves the message held, or saves it
// without the files still uploading.
test('a sheet swiped away saves the edit', async () => {
  const { scheduler, called, session } = await queued([{ type: 'Fix the header first', swipe: true }]);
  await editQ2(scheduler);
  expect(called('sessions.queue.update').map(call => call.params)).toEqual([{ ...q2, text: 'Fix the header first', expected: started }]);
  expect(called('sessions.queue.release').map(call => call.params)).toEqual([q2]);
  session.release();
});

// Defect (H2): an edit with a file still uploading is saved without it once its sheet is swiped
// away, or it is lost.
test('an edit with a file still uploading stays when its sheet is swiped away', async () => {
  const open = deferred();
  const { scheduler, called, client, session } = await queued([{ type: 'Fix the header first', wait: open.promise, swipe: true }]);
  await editQ2(scheduler);
  await act(async () => { client.addUpload(queuedEditDraftKey(DEMO, 'session-2', 'q2'), { id: 'u1', name: 'plan.md', mimeType: 'text/markdown', size: 6, kind: 'file', state: 'uploading', progress: 0.5, uri: 'file:///plan.md' }, () => {}); });
  await act(async () => open.resolve());
  await settle(scheduler);
  expect(called('sessions.queue.update')).toHaveLength(0);
  expect(called('sessions.queue.release')).toHaveLength(0);
  expect(queuedEditOf(DEMO, 'session-2')).toMatchObject({ queueId: 'q2', text: 'Fix the header first' });
  expect(screen.getByRole('button', { name: 'Fix the header first, open edit' })).toBeOnTheScreen();
  session.release();
});

// Defects: Edit on a second line drops the first edit, or holds the second before the first is
// saved; a first save that fails hands editing to the second line anyway.
test('Edit on another line saves the open edit first, and opens it again while it can not be saved', async () => {
  const { scheduler, called, fail, opened, session } = await queued([{ type: 'Fix the header first', swipe: true }, { stay: true }]);
  fail.set('sessions.queue.update', refusal('queue_held', 'Another client holds this queued message'));
  await editQ2(scheduler);
  expect(queuedEditOf(DEMO, 'session-2')?.error).toBe('Another device is editing this message.');
  fail.set('sessions.queue.update', refusal('queue_held', 'Another client holds this queued message'));
  await fireEvent.press(screen.getByRole('button', { name: 'First queued, actions' }));
  await settle(scheduler);
  expect(called('sessions.queue.hold').map(call => call.params)).toEqual([q2]);
  expect(queuedEditOf(DEMO, 'session-2')?.queueId).toBe('q2');
  expect(opened.filter(([kind]) => kind === 'queued-edit').map(([, props]) => (props as QueuedEditProps).queueId)).toEqual(['q2', 'q2']);
  session.release();
});

// Defects (H3): an edit whose message was sent anyway is lost on a swipe, or sends itself.
test('an edit whose message left the queue stays on its line until Send or Discard', async () => {
  const open = deferred();
  const { scheduler, source, called, session } = await queued([{ type: 'Fix the header at 390px', wait: open.promise, swipe: true }]);
  await editQ2(scheduler);
  await source.call('sessions.queue.remove', q2);
  await settle(scheduler);
  await act(async () => open.resolve());
  await settle(scheduler);
  expect(screen.getByText('No longer queued')).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Fix the header at 390px, open edit' })).toBeOnTheScreen();
  expect(called('sessions.queue')).toHaveLength(0);
  expect(queuedEditOf(DEMO, 'session-2')).toMatchObject({ queueId: 'q2', text: 'Fix the header at 390px' });
  session.release();
});

// Defects: an edit whose message was sent anyway goes nowhere, or sending it takes the draft with
// it; or it shows nowhere between the machine taking it and its queue showing it (R3-M1).
test('an edit whose message left the queue goes as a new message and the draft stays', async () => {
  updatePrefs({ followUp: 'queue' });
  const open = deferred();
  const { scheduler, source, called, session } = await queued([
    { type: 'Fix the header at 390px', wait: open.promise, swipe: true },
    { decide: { action: 'send', text: 'Fix the header at 390px', attachments: [shot] } },
  ]);
  await editQ2(scheduler);
  await source.call('sessions.queue.remove', q2);
  await settle(scheduler);
  await act(async () => open.resolve());
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Fix the header at 390px, open edit' }));
  await act(async () => {});
  // R3-M1: taken by the machine and not in its queue yet, it stands as its queued line.
  expect(queuedEditOf(DEMO, 'session-2')).toBeUndefined();
  expect(screen.getByTestId('queue-pending')).toHaveTextContent('Fix the header at 390px');
  await settle(scheduler);
  expect(screen.queryByTestId('queue-pending')).toBeNull();
  expect(screen.getByText('Fix the header at 390px')).toBeOnTheScreen();
  expect(called('sessions.queue').map(call => call.params)).toEqual([{ sessionId: 'session-2', text: 'Fix the header at 390px', attachments: [shot], followUp: 'queue' }]);
  expect(called('sessions.queue.update')).toHaveLength(0);
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('My own draft');
  session.release();
});

// Defects (R4-M3): the composer's own message on its way takes the place of the line of an edit
// sent as new that the machine took and doesn't show yet, so that message shows nowhere.
test("an edit sent as new and the composer's own message both show while they wait for the machine", async () => {
  updatePrefs({ followUp: 'queue' });
  const open = deferred(), held = deferred();
  const { scheduler, source, gate, session } = await queued([
    { type: 'Fix the header at 390px', wait: open.promise, swipe: true },
    { decide: { action: 'send', text: 'Fix the header at 390px', attachments: [shot] } },
  ]);
  await editQ2(scheduler);
  await source.call('sessions.queue.remove', q2);
  await settle(scheduler);
  await act(async () => open.resolve());
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Fix the header at 390px, open edit' }));
  await act(async () => {});
  gate.set('sessions.queue', held.promise);
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await act(async () => {});
  const lines = screen.getAllByTestId('queue-pending');
  expect(lines).toHaveLength(2);
  expect(lines[0]).toHaveTextContent('My own draft');
  expect(lines[1]).toHaveTextContent('Fix the header at 390px');
  await act(async () => held.resolve());
  await settle(scheduler);
  expect(screen.queryByTestId('queue-pending')).toBeNull();
  session.release();
});

// Defects (D116): the receipt for Send as new ends the edit while the machine still holds the
// message for its Undo window, so Undo puts the message into the draft and the edit is gone; or
// the edit outlives a window that ran out.
async function fieldEditSentAsNew() {
  updatePrefs({ followUp: 'queue', undoSend: true });
  const world = await queued([], '');
  await editQ2(world.scheduler);
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Fix the header at 390px');
  await world.source.call('sessions.queue.remove', q2);
  await settle(world.scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Send as new message' }));
  await settle(world.scheduler);
  expect(queuedEditOf(DEMO, 'session-2')).toMatchObject({ queueId: 'q2', saving: true });
  return world;
}
const ownDraft = (client: ClientCommands) => client.getSnapshot().drafts.get(draftKey(DEMO, { sessionId: 'session-2' }))?.text ?? '';

test('Undo of a field edit sent as new gives it back to the field, not to the draft', async () => {
  const { scheduler, called, client, session } = await fieldEditSentAsNew();
  await fireEvent.press(screen.getByRole('button', { name: 'Undo send' }));
  await settle(scheduler);
  expect(called('sessions.undoSend')).toHaveLength(1);
  expect(queuedEditOf(DEMO, 'session-2')).toMatchObject({ queueId: 'q2', inField: true, saving: false, text: 'Fix the header at 390px' });
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('Fix the header at 390px');
  expect(ownDraft(client)).toBe('');
  session.release();
});

test('a field edit sent as new ends once its Undo window ran out', async () => {
  const { scheduler, client, session } = await fieldEditSentAsNew();
  await settle(scheduler, 2500);
  expect(queuedEditOf(DEMO, 'session-2')).toBeUndefined();
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('');
  expect(screen.getByText('Fix the header at 390px')).toBeOnTheScreen();
  expect(ownDraft(client)).toBe('');
  session.release();
});

test('Undo of a sheet edit sent as new gives it back to the edit, not to the draft', async () => {
  updatePrefs({ followUp: 'queue', undoSend: true });
  const open = deferred();
  const { scheduler, source, called, client, session } = await queued([
    { type: 'Fix the header at 390px', wait: open.promise, swipe: true },
    { decide: { action: 'send', text: 'Fix the header at 390px', attachments: [shot] } },
  ]);
  await editQ2(scheduler);
  await source.call('sessions.queue.remove', q2);
  await settle(scheduler);
  await act(async () => open.resolve());
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Fix the header at 390px, open edit' }));
  await settle(scheduler);
  expect(queuedEditOf(DEMO, 'session-2')).toMatchObject({ queueId: 'q2', saving: true });
  // The held message stands as its own line; the edit's line would say the same thing twice.
  expect(screen.getAllByText('Fix the header at 390px')).toHaveLength(1);
  await fireEvent.press(screen.getByRole('button', { name: 'Undo send' }));
  await settle(scheduler);
  expect(called('sessions.undoSend')).toHaveLength(1);
  expect(queuedEditOf(DEMO, 'session-2')).toMatchObject({ queueId: 'q2', saving: false, text: 'Fix the header at 390px' });
  expect(ownDraft(client)).toBe('My own draft');
  session.release();
});

// Defects (R2-H1): a new message the machine didn't confirm goes again under a new command, so it
// could arrive twice, or the edit ends before the machine took it.
test('a new message the machine did not confirm goes again only as the same command', async () => {
  updatePrefs({ followUp: 'queue' });
  const open = deferred();
  const send: QueuedEditResult = { action: 'send', text: 'Fix the header at 390px', attachments: [shot] };
  const { scheduler, source, commands, fail, session } = await queued([
    { type: 'Fix the header at 390px', wait: open.promise, swipe: true },
    { decide: send },
    { decide: send },
  ]);
  await editQ2(scheduler);
  await source.call('sessions.queue.remove', q2);
  await settle(scheduler);
  await act(async () => open.resolve());
  await settle(scheduler);
  fail.set('sessions.queue', new HostError('The connection dropped before the answer', { uncertain: true }));
  await fireEvent.press(screen.getByRole('button', { name: 'Fix the header at 390px, open edit' }));
  await settle(scheduler);
  expect(queuedEditOf(DEMO, 'session-2')).toMatchObject({ unconfirmed: true, error: 'The machine didn’t confirm this message. Send it again to repeat it.' });
  expect(screen.getByText('Not confirmed')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Fix the header at 390px, open edit' }));
  await settle(scheduler);
  const sends = commands.filter(entry => entry.method === 'sessions.queue');
  expect(sends).toHaveLength(2);
  expect(sends[1]!.commandId).toBe(sends[0]!.commandId);
  expect(queuedEditOf(DEMO, 'session-2')).toBeUndefined();
  session.release();
});

// Defects (H4): a refused hold ends the edit or leaves it looking held, or the edit never asks
// again once no device shows a hold on the message.
test('a refused hold keeps the edit and asks again once no device holds the message', async () => {
  const { scheduler, fail, called, session } = await queued([{ type: 'Fix the header first', stay: true }]);
  fail.set('sessions.queue.hold', refusal('queue_held', 'Another client holds this queued message'));
  await editQ2(scheduler);
  expect(called('sessions.queue.hold')).toHaveLength(2);
  expect(queuedEditOf(DEMO, 'session-2')).toMatchObject({ text: 'Fix the header first', hold: { kind: 'held' } });
  session.release();
});

// Defects: Edit with an empty field still opens the sheet, the field keeps showing the draft, the
// message's files or the Cancel edit pill are missing, or the message is not held.
test('Edit with an empty field edits the message in the field', async () => {
  const { scheduler, called, opened, session } = await queued([], '  ');
  await editQ2(scheduler);
  expect(opened.map(([kind]) => kind)).toEqual(['queued-message']);
  expect(called('sessions.queue.hold').map(call => call.params)).toEqual([q2]);
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('Fix the header');
  expect(screen.getByRole('button', { name: 'Remove notes.md' })).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Cancel edit' })).toBeOnTheScreen();
  expect(screen.queryByText('Editing')).not.toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Fix the header, open edit' }).props.accessibilityHint).toBe('Editing');
  session.release();
});

// Defects: the strip draws only the text, so files a desktop queued are invisible on the phone;
// a files-only message reads as a count with no names.
test("the queue shows each message's files by name, a files-only message as its files alone", async () => {
  const { scheduler, source, session } = await queued([]);
  await act(async () => { await source.call('sessions.queue', { sessionId: 'session-2', text: '', attachments: [shot], followUp: 'queue' }, { commandId: 'q3' }); });
  await settle(scheduler);
  const queue = within(screen.getByTestId('queue'));
  expect(queue.getAllByTestId('queued-file').map(file => file.props.accessibilityLabel)).toEqual(['notes.md, from a computer', 'shot.png, from a computer', 'shot.png, from a computer']);
  expect(queue.getByText('Fix the header')).toBeOnTheScreen();
  expect(queue.queryByText('1 attachment')).toBeNull();
  expect(queue.getByRole('button', { name: '1 attachment, actions' })).toBeOnTheScreen();
  session.release();
});

// Defects: a file removed from the field edit still goes with the saved message.
test('a file removed from the field edit is left out of the saved message', async () => {
  const { scheduler, called, session } = await queued([], '');
  await editQ2(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Remove notes.md' }));
  await fireEvent.press(screen.getByRole('button', { name: 'Save' }));
  await settle(scheduler);
  expect(called('sessions.queue.update').map(call => call.params)).toEqual([{ ...q2, text: 'Fix the header', attachments: [stamped(shot)], expected: started }]);
  session.release();
});

// Defects: Save in the field sends the edit as a new message, keeps the hold, or leaves the
// message's text in the field afterwards.
test('Save in the field puts the edit back on the message and empties the field', async () => {
  const { scheduler, called, session } = await queued([], '');
  await editQ2(scheduler);
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Fix the header at 390px');
  await fireEvent.press(screen.getByRole('button', { name: 'Save' }));
  await settle(scheduler);
  expect(called('sessions.queue.update').map(call => call.params)).toEqual([{ ...q2, text: 'Fix the header at 390px', expected: started }]);
  expect(called('sessions.queue.release').map(call => call.params)).toEqual([q2]);
  expect(called('sessions.queue')).toHaveLength(0);
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('');
  expect(queuedEditOf(DEMO, 'session-2')).toBeUndefined();
  session.release();
});

// Defects: Cancel edit saves what was typed or keeps the hold.
test('Cancel edit gives the message back unchanged and empties the field', async () => {
  const { scheduler, called, session } = await queued([], '');
  await editQ2(scheduler);
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Something else');
  await fireEvent.press(screen.getByRole('button', { name: 'Cancel edit' }));
  await settle(scheduler);
  expect(called('sessions.queue.update')).toHaveLength(0);
  expect(called('sessions.queue.release').map(call => call.params)).toEqual([q2]);
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('');
  session.release();
});

// Defects: Edit on the last turn fills the draft behind the field's edit, so the recalled turn
// stays hidden, or drops the edit unsaved.
test('Edit on the last turn saves the field edit and shows the recalled turn', async () => {
  const { scheduler, called, editLast, session } = await queued([], '');
  await editQ2(scheduler);
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Fix the header at 390px');
  await editLast('Start working');
  expect(called('sessions.queue.update').map(call => call.params)).toEqual([{ ...q2, text: 'Fix the header at 390px', expected: started }]);
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('Start working');
  expect(queuedEditOf(DEMO, 'session-2')).toBeUndefined();
  session.release();
});

// Defects: Edit on another line while one is open in the field drops it, or opens the next in
// its sheet though the field is still the user's to type in.
test('Edit on another line saves the field edit and opens the next one in the field', async () => {
  const { scheduler, called, opened, session } = await queued([], '');
  await editQ2(scheduler);
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Fix the header at 390px');
  await fireEvent.press(screen.getByRole('button', { name: 'First queued, actions' }));
  await settle(scheduler);
  expect(called('sessions.queue.update').map(call => call.params)).toEqual([{ ...q2, text: 'Fix the header at 390px', expected: started }]);
  expect(opened.map(([kind]) => kind)).toEqual(['queued-message', 'queued-message']);
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('First queued');
  expect(queuedEditOf(DEMO, 'session-2')).toMatchObject({ queueId: 'q1', inField: true });
  session.release();
});

// Defects: leaving the chat mid-edit loses the edit or leaves the message held, so the queue
// waits for an edit nobody sees.
test('leaving the chat saves the field edit', async () => {
  const { scheduler, called, session } = await queued([], '');
  await editQ2(scheduler);
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Fix the header at 390px');
  // The chat closes; the app's client, which every chat shares, stays.
  await act(async () => { screen.rerender(<ChatHarness sessionId="session-2"><></></ChatHarness>); });
  await settle(scheduler);
  expect(called('sessions.queue.update').map(call => call.params)).toEqual([{ ...q2, text: 'Fix the header at 390px', expected: started }]);
  expect(called('sessions.queue.release').map(call => call.params)).toEqual([q2]);
  session.release();
});

// Defects: an edit in the field whose message was sent anyway loses what was typed, still offers
// Save, or an untouched one stays open with nothing left to decide.
test('a field edit whose message left the queue offers Send as new message or Discard', async () => {
  const { scheduler, source, called, session } = await queued([], '');
  await editQ2(scheduler);
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Fix the header at 390px');
  await source.call('sessions.queue.remove', q2);
  await settle(scheduler);
  expect(screen.getByText('This message was sent before you saved, as it was. Your edit is still here.')).toBeOnTheScreen();
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('Fix the header at 390px');
  expect(screen.getByRole('button', { name: 'Send as new message' })).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Discard' }));
  await settle(scheduler);
  expect(called('sessions.queue.update')).toHaveLength(0);
  expect(queuedEditOf(DEMO, 'session-2')).toBeUndefined();
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('');

  await source.call('sessions.queue', { sessionId: 'session-2', text: 'Check Safari', followUp: 'queue' }, { commandId: 'q3' });
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Check Safari, actions' }));
  await settle(scheduler);
  await source.call('sessions.queue.remove', { sessionId: 'session-2', queueId: 'q3' });
  await settle(scheduler);
  expect(queuedEditOf(DEMO, 'session-2')).toBeUndefined();
  session.release();
});

// Defects: a refused save in the field closes the edit or empties the field, or Stop is gone
// from beside Save while the turn runs.
test('a refused save keeps the field edit with the reason, and Stop stays beside Save', async () => {
  const { scheduler, called, fail, session } = await queued([], '');
  fail.set('sessions.queue.update', refusal('attachment_unavailable', 'The attachment is no longer available'));
  await editQ2(scheduler);
  expect(screen.getByRole('button', { name: 'Stop' })).toBeOnTheScreen();
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Fix the header first');
  await fireEvent.press(screen.getByRole('button', { name: 'Save' }));
  await settle(scheduler);
  expect(called('sessions.queue.release')).toHaveLength(0);
  expect(screen.getByText('The attachment is no longer available')).toBeOnTheScreen();
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('Fix the header first');
  expect(screen.getByText('Not saved')).toBeOnTheScreen();
  session.release();
});

// Defect: the field edit is not saved before iOS suspends the app, when the dropped connection
// ends the hold and the message could go as it was.
test('going to the background saves the field edit', async () => {
  const listeners: ((state: AppStateStatus) => void)[] = [];
  jest.spyOn(AppState, 'addEventListener').mockImplementation(((_type: string, listener: (state: AppStateStatus) => void) => {
    listeners.push(listener);
    return { remove: () => {} };
  }) as never);
  const { scheduler, called, session } = await queued([], '');
  await editQ2(scheduler);
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Fix the header first');
  await act(async () => { for (const listener of listeners) listener('background'); });
  await settle(scheduler);
  expect(called('sessions.queue.update').map(call => call.params)).toEqual([{ ...q2, text: 'Fix the header first', expected: started }]);
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('');
  jest.restoreAllMocks();
  session.release();
});

// Defects (D275): a field save refused over another device's version closes the edit or saves
// over it; Use newer leaves the old text or the files picked for the edit; the next save names
// the old version.
test('a field save refused over a newer version offers Use newer, which replaces the edit', async () => {
  const { scheduler, source, called, session } = await queued([], '');
  await editQ2(scheduler);
  await source.call('sessions.queue.update', { ...q2, text: 'Fix the header on iPad', attachments: [shot] });
  await settle(scheduler);
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Fix the header first');
  await fireEvent.press(screen.getByRole('button', { name: 'Save' }));
  await settle(scheduler);
  expect(screen.getByText('Changed on another device')).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Save' })).toBeDisabled();
  await fireEvent.press(screen.getByRole('button', { name: 'Use newer' }));
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('Fix the header on iPad');
  expect(screen.queryByRole('button', { name: 'Remove notes.md' })).toBeNull();
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Fix the header on iPad and at 390px');
  await fireEvent.press(screen.getByRole('button', { name: 'Save' }));
  await settle(scheduler);
  expect(called('sessions.queue.update').map(call => call.params).at(-1)).toEqual({ ...q2, text: 'Fix the header on iPad and at 390px', expected: { text: 'Fix the header on iPad', attachments: [stamped(shot)] } });
  expect(queuedEditOf(DEMO, 'session-2')).toBeUndefined();
  session.release();
});

const MENTION = 'Ask [@@Nightly triage](automation:nightly-triage) to file it';
const MENTION_SHOWN = 'Ask @@Nightly triage to file it';
const SENDS = ['sessions.editLastTurn', 'sessions.queue', 'sessions.steer', 'sessions.send'];

test('a queued mention reads as its name, edits as @@ and its name, and saves the automation it names', async () => {
  const { scheduler, source, called, editLast, session } = await queued([], '');
  await act(async () => { await source.call('sessions.queue.update', { ...q2, text: MENTION }); });
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Ask Nightly triage to file it, actions' }));
  await settle(scheduler);
  expect(screen.getByLabelText('Message')).toHaveDisplayValue(MENTION_SHOWN);
  await fireEvent.changeText(screen.getByLabelText('Message'), `${MENTION_SHOWN} today`);
  await editLast('Start working');
  expect(called('sessions.queue.update').at(-1)?.params).toMatchObject({ ...q2, text: `${MENTION} today` });
  session.release();
});

test('an edited last turn shows its mention as @@ and the name, and resends the automation it names', async () => {
  const { scheduler, called, editLast, session } = await queued([], '');
  await editLast(MENTION);
  expect(screen.getByLabelText('Message')).toHaveDisplayValue(MENTION_SHOWN);
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(scheduler);
  const texts = SENDS.flatMap(method => called(method).map(call => (call.params as { text?: string }).text));
  expect(texts).toContain(MENTION);
  expect(texts).not.toContain(MENTION_SHOWN);
  session.release();
});
