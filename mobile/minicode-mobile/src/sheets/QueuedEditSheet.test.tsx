import { act, fireEvent, render, screen } from '@testing-library/react-native';
import { AppState, StyleSheet, type AppStateStatus } from 'react-native';
import * as DocumentPicker from 'expo-document-picker';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { type EditHold } from '@minicode/core';
import { DEFAULT_APPEARANCE, deriveTheme } from '@minicode/theme';
import { disposeMachineData } from '../data/sourceData';
import { patchQueuedEdit, queuedEditOf, setQueuedEdit, type QueuedEditResult } from '../chat/queuedEdits';
import { ChatHarness, DEMO, openSession } from '../testing/chat';
import { fakeFileSystem } from '../testing/fakeFileSystem';
import { counted, settle } from '../testing/home';
import { serveDemo } from '../testing/machines';
import { QueuedEditSheet } from './QueuedEditSheet';
import { openSheetUntilClosed } from './sheetContext';

// The sheet's Attach opens the attach sheet through `openSheetUntilClosed` (D04), which the
// harness has no provider to present.
jest.mock('./sheetContext', () => ({ ...jest.requireActual('./sheetContext'), openSheetUntilClosed: jest.fn() }));

const notes = { name: 'notes.md', mimeType: 'text/markdown', kind: 'file', size: 7, path: '/repo/notes.md' } as const;
const shot = { name: 'shot.png', mimeType: 'image/png', kind: 'image', size: 4, path: '/repo/shot.png' } as const;
const held: EditHold = { kind: 'held', connection: undefined, seen: true };

const currentState = Object.getOwnPropertyDescriptor(AppState, 'currentState')!;
beforeEach(() => {
  jest.useFakeTimers();
  Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true, writable: true });
});
afterEach(() => {
  setQueuedEdit(DEMO, 'session-2', undefined);
  disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers();
  Object.defineProperty(AppState, 'currentState', currentState);
  jest.mocked(openSheetUntilClosed).mockReset();
  jest.mocked(DocumentPicker.getDocumentAsync).mockReset().mockResolvedValue({ canceled: true, assets: null });
  jest.restoreAllMocks();
});

/**
 * The sheet on q2 "Fix the header" (notes.md, shot.png), second of two queued behind session-2's
 * turn, with its edit held. `decide` answers what the composer would: true unless told otherwise.
 */
async function sheet(hold: EditHold = held, decide = jest.fn(async (_result: QueuedEditResult) => true)) {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  const recorded = counted(source);
  serveDemo(recorded.host);
  await source.call('sessions.send', { sessionId: 'session-2', text: 'Start working' });
  await source.call('sessions.queue', { sessionId: 'session-2', text: 'First queued', followUp: 'queue' }, { commandId: 'q1' });
  await source.call('sessions.queue', { sessionId: 'session-2', text: 'Fix the header', attachments: [notes, shot], followUp: 'queue' }, { commandId: 'q2' });
  setQueuedEdit(DEMO, 'session-2', { queueId: 'q2', original: { text: 'Fix the header', files: [notes, shot] }, text: 'Fix the header', kept: [notes, shot], hold, saving: false });
  const session = openSession('session-2');
  const resolve = jest.fn();
  const view = await render(<ChatHarness sessionId="session-2">
    <QueuedEditSheet machineKey={DEMO} sessionId="session-2" queueId="q2" decide={decide} openAttachment={openSheetUntilClosed} data={undefined} resolve={resolve} />
  </ChatHarness>);
  await settle(scheduler);
  /** Ends this sheet before the next one in the same test. */
  const close = () => { view.unmount(); session.release(); setQueuedEdit(DEMO, 'session-2', undefined); };
  return { scheduler, source, session, resolve, decide, close, ...recorded };
}
async function press(name: string, scheduler: ReturnType<typeof createManualScheduler>) {
  await fireEvent.press(screen.getByRole('button', { name }));
  await settle(scheduler);
}
const field = () => screen.getByLabelText('Queued message');

// Defects: the sheet shows a part of the message, no tag or place, cannot save it, closes before
// the decision went through, or saves files it did not change.
test('shows the whole queued message with its tag and saves its text', async () => {
  const { scheduler, session, resolve, decide } = await sheet();
  expect(screen.getByText('Editing')).toBeOnTheScreen();
  expect(screen.getByText('· 2 of 2')).toBeOnTheScreen();
  expect(field()).toHaveDisplayValue('Fix the header');
  expect(screen.getByRole('button', { name: 'Remove notes.md' })).toBeOnTheScreen();
  await fireEvent.changeText(field(), ' Fix the header at 390px ');
  expect(queuedEditOf(DEMO, 'session-2')?.text).toBe(' Fix the header at 390px ');
  await press('Save', scheduler);
  expect(decide).toHaveBeenCalledWith({ action: 'save', text: 'Fix the header at 390px' });
  expect(resolve).toHaveBeenCalledWith({ action: 'save', text: 'Fix the header at 390px' });
  session.release();
});

// Defects: a removed file stays on the message, Cancel saves, or an emptied edit saves as empty.
test('saves the files left after a removal, gives an untouched edit back, and removes an emptied one', async () => {
  const first = await sheet();
  await press('Cancel', first.scheduler);
  expect(first.resolve).toHaveBeenLastCalledWith({ action: 'cancel' });
  first.close();

  const second = await sheet();
  await press('Remove notes.md', second.scheduler);
  await press('Save', second.scheduler);
  expect(second.resolve).toHaveBeenLastCalledWith({ action: 'save', text: 'Fix the header', attachments: [shot] });
  second.close();

  const third = await sheet();
  await press('Remove notes.md', third.scheduler);
  await press('Remove shot.png', third.scheduler);
  await fireEvent.changeText(field(), '  ');
  expect(screen.getByRole('button', { name: 'Remove' })).toBeOnTheScreen();
  await press('Remove', third.scheduler);
  expect(third.resolve).toHaveBeenLastCalledWith({ action: 'remove' });
  third.session.release();
});

// Defects (H1): a decision the machine refused closes the sheet and loses the edit, or the sheet
// stays editable while a decision travels.
test('stays open with the reason when the decision did not go through, and is read-only while it travels', async () => {
  let answer!: (ok: boolean) => void;
  const decide = jest.fn((_result: QueuedEditResult) => {
    patchQueuedEdit(DEMO, 'session-2', 'q2', edit => ({ ...edit, saving: true }));
    return new Promise<boolean>(done => { answer = done; });
  });
  const { scheduler, session, resolve } = await sheet(held, decide);
  await fireEvent.changeText(field(), 'Fix the header first');
  await press('Save', scheduler);
  expect(screen.getByRole('button', { name: 'Saving…' })).toBeDisabled();
  expect(field().props.editable).toBe(false);
  await act(async () => {
    patchQueuedEdit(DEMO, 'session-2', 'q2', edit => ({ ...edit, saving: false, error: 'The attachment is no longer available' }));
    answer(false);
  });
  await settle(scheduler);
  expect(resolve).not.toHaveBeenCalled();
  expect(screen.getByText('The attachment is no longer available')).toBeOnTheScreen();
  expect(field()).toHaveDisplayValue('Fix the header first');
  session.release();
});

// Defects: a picked file never uploads or never reaches the saved message, or Attach offers a
// note card the queued message cannot take.
test('adds a picked file to the message', async () => {
  const { scheduler, session, resolve } = await sheet();
  fakeFileSystem.writeText('file:///fake/picked/plan.md', '# plan');
  jest.mocked(openSheetUntilClosed).mockResolvedValueOnce('files');
  jest.mocked(DocumentPicker.getDocumentAsync).mockResolvedValueOnce({ canceled: false, assets: [{ uri: 'file:///fake/picked/plan.md', name: 'plan.md', size: 6, mimeType: 'text/markdown', lastModified: 0 }] });
  await press('Attach', scheduler);
  expect(jest.mocked(openSheetUntilClosed).mock.calls[0]!.slice(0, 2)).toEqual(['attach', { mcp: false, queuedEdit: true }]);
  expect(screen.getByRole('button', { name: 'Remove plan.md' })).toBeOnTheScreen();
  await press('Save', scheduler);
  expect(resolve).toHaveBeenLastCalledWith({ action: 'save', text: 'Fix the header', attachments: [notes, shot, expect.objectContaining({ name: 'plan.md', blobId: expect.any(String) })] });
  session.release();
});

// Defects: the edit is lost once its message was sent anyway, or Save still targets the gone message.
test('once the message left the queue, offers to send the edit as a new message or discard it', async () => {
  const { scheduler, source, session, resolve } = await sheet();
  await fireEvent.changeText(field(), 'Fix the header at 390px');
  await source.call('sessions.queue.remove', { sessionId: 'session-2', queueId: 'q2' });
  await settle(scheduler);
  expect(screen.getByText('No longer queued')).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Save' })).not.toBeOnTheScreen();
  await press('Send as new message', scheduler);
  expect(resolve).toHaveBeenLastCalledWith({ action: 'send', text: 'Fix the header at 390px', attachments: [notes, shot] });
  session.release();
});

// Defect: an untouched edit stays open after its message was sent, asking about nothing.
test('closes an untouched edit once its message left the queue', async () => {
  const { scheduler, source, session, resolve } = await sheet();
  await source.call('sessions.queue.remove', { sessionId: 'session-2', queueId: 'q2' });
  await settle(scheduler);
  expect(resolve).toHaveBeenLastCalledWith({ action: 'cancel' });
  session.release();
});

// Defects (H4): the sheet reads as held before the machine answered, or when another device
// holds the message or the connection that held it dropped.
test('says when the message is not held', async () => {
  const asking = await sheet({ kind: 'asking', connection: undefined });
  expect(screen.getByText('Holding…')).toBeOnTheScreen();
  asking.close();

  const elsewhere = await sheet({ kind: 'unheld', elsewhere: true });
  expect(screen.getByText('Another device is editing this message.')).toBeOnTheScreen();
  await act(async () => patchQueuedEdit(DEMO, 'session-2', 'q2', edit => ({ ...edit, hold: { kind: 'unheld', elsewhere: false } })));
  expect(screen.getByText(/^Not held/)).toBeOnTheScreen();
  elsewhere.session.release();
});

// Defects (R2-H4): a change another device saved shows nothing, Save goes over it before the user
// picked, or Use newer keeps the edit's own text or files.
test('shows a change another device saved and saves only once a version is kept', async () => {
  const { scheduler, session, decide } = await sheet();
  await act(async () => patchQueuedEdit(DEMO, 'session-2', 'q2', edit => ({ ...edit, text: 'Fix the header first', conflict: { text: 'Fix the header on iPad', files: [notes] } })));
  expect(screen.getByText('Changed on another device')).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Save' })).toBeDisabled();
  await press('Use newer', scheduler);
  expect(field()).toHaveDisplayValue('Fix the header on iPad');
  expect(screen.queryByRole('button', { name: 'Remove shot.png' })).not.toBeOnTheScreen();
  await fireEvent.changeText(field(), 'Fix the header on iPad and at 390px');
  await press('Save', scheduler);
  expect(decide).toHaveBeenCalledWith({ action: 'save', text: 'Fix the header on iPad and at 390px' });
  session.release();
});

// Defect (R2-H4): Keep mine measures the edit against the old version, so the files that differ
// from the newer one are left out of the save.
test('keeps the edit over the newer version, its files included where they differ', async () => {
  const { scheduler, session, decide } = await sheet();
  await act(async () => patchQueuedEdit(DEMO, 'session-2', 'q2', edit => ({ ...edit, conflict: { text: 'Fix the header on iPad', files: [notes] } })));
  await press('Keep mine', scheduler);
  await fireEvent.changeText(field(), 'Fix the header at 390px');
  await press('Save', scheduler);
  expect(decide).toHaveBeenCalledWith({ action: 'save', text: 'Fix the header at 390px', attachments: [notes, shot] });
  session.release();
});

// Defects (R2-H1): a message sent without the machine confirming it can be changed before it goes
// again, so the repeat is not the same message.
test('repeats an unconfirmed message as it was', async () => {
  const { scheduler, source, session, decide } = await sheet();
  await fireEvent.changeText(field(), 'Fix the header at 390px');
  await source.call('sessions.queue.remove', { sessionId: 'session-2', queueId: 'q2' });
  await settle(scheduler);
  await act(async () => patchQueuedEdit(DEMO, 'session-2', 'q2', edit => ({ ...edit, unconfirmed: true, error: 'The machine didn’t confirm this message. Send it again to repeat it.' })));
  expect(field().props.editable).toBe(false);
  await press('Send again', scheduler);
  expect(decide).toHaveBeenCalledWith({ action: 'send', text: 'Fix the header at 390px', attachments: [notes, shot] });
  session.release();
});

// Defects: Stop is out of reach while editing, or stops a turn that is not running.
test('keeps Stop beside Save while the turn runs', async () => {
  const { scheduler, session, called } = await sheet();
  const runId = session.value()!.runId!;
  await press('Stop', scheduler);
  expect(called('sessions.cancel').map(call => call.params)).toEqual([{ sessionId: 'session-2', runId }]);
  session.release();
});

// Defect: the edit is not saved before iOS suspends the app, when the dropped connection ends the
// hold and the message could go as it was.
test('saves the edit on going to the background', async () => {
  const listeners: ((state: AppStateStatus) => void)[] = [];
  jest.spyOn(AppState, 'addEventListener').mockImplementation(((_type: string, listener: (state: AppStateStatus) => void) => {
    listeners.push(listener);
    return { remove: () => {} };
  }) as never);
  const { scheduler, session, resolve, decide } = await sheet();
  await fireEvent.changeText(field(), 'Fix the header first');
  await act(async () => { for (const listener of listeners) listener('background'); });
  await settle(scheduler);
  expect(decide).toHaveBeenCalledWith({ action: 'save', text: 'Fix the header first' });
  expect(resolve).toHaveBeenCalledWith({ action: 'save', text: 'Fix the header first' });
  session.release();
});

// Defects: the edited message's field wears the dashed outline the owner rejected, or loses the
// accent's tint that marks it as an edit.
test('tints the field with the accent instead of a dashed outline', async () => {
  const { session } = await sheet();
  const style = StyleSheet.flatten(screen.getByTestId('queued-edit-field').props.style);
  expect(style.borderStyle).not.toBe('dashed');
  expect(style.backgroundColor).toBe(deriveTheme(DEFAULT_APPEARANCE).accentSoft);
  session.release();
});
