import { DONE_HELD_MS, STOP_AND_ARCHIVE, activeRun } from '@minicode/core';
import { NEW_ROUTINE_REQUEST } from '@minicode/minibot';
import { act, fireEvent, render, waitFor, within } from '@testing-library/react-native';
import { LiveApp } from './LiveApp';
import { HostError } from '@minicode/host';
import { File } from 'expo-file-system';
import { presentedSheets, settleSheets } from '@minicode/modals/testing';
import * as DocumentPicker from 'expo-document-picker';
import * as ImagePicker from 'expo-image-picker';
import { AccessibilityInfo, Linking, Share, StyleSheet } from 'react-native';
import * as Clipboard from 'expo-clipboard';
import type { AccountProvider, AccountsSnapshot, AccountsTopicParams, AutomationUpsert } from '@minicode/protocol';
import type { SubscriptionHandlers } from '@minicode/host';
import { createSyntheticRuntime } from '../app/source.synthetic';
import { archivedActions, archiveWithMessage, fixture, leave, navigationSettled, openChild, openSide, settings, sheetOpened, topConversation } from './journeys.fixture';

beforeEach(() => { jest.useFakeTimers(); jest.clearAllMocks(); });
afterEach(() => { jest.useRealTimers(); jest.restoreAllMocks(); });

test('a synthetic dev destination opens the sub-agents list, or a built-in run on its own page', async () => {
  const runtime = await createSyntheticRuntime('populated');
  const list = await render(<LiveApp runtime={runtime} previewPath="subagents/minibot-synthetic/native-agent-parent" />);
  await sheetOpened();
  expect(list.getByRole('button', { name: /^Waiting reviewer,/ })).toBeOnTheScreen();
  await list.unmount();
  const view = await render(<LiveApp runtime={await createSyntheticRuntime('populated')} previewPath="subagents/minibot-synthetic/native-agent-parent/native-wait" />);
  await navigationSettled();
  expect(view.queryByTestId('subagents-sheet')).not.toBeOnTheScreen();
  expect(within(view.getByTestId('subagent-run')).getByRole('button', { name: 'Allow' })).toBeOnTheScreen();
  await view.unmount();
});

test('a child opens as a read-only conversation page with its runtime and actions', async () => {
  const runtime = await createSyntheticRuntime('populated');
  const view = await render(<LiveApp runtime={runtime} previewPath="subagents/minibot-synthetic/agent-parent/agent/agent-token-fixer" />);
  await navigationSettled();
  expect(view.queryByTestId('subagents-sheet')).not.toBeOnTheScreen();
  expect(topConversation(view).getByText('Token refresh now retries once on a 401; the race is fixed.')).toBeOnTheScreen();
  expect(topConversation(view).queryByTestId('live-composer')).not.toBeOnTheScreen();
  await fireEvent.press(view.getByRole('button', { name: /^Token fixer, .+ · Read only$/ })); await sheetOpened();
  expect(view.getByRole('button', { name: 'Archive' })).toBeOnTheScreen();
  await view.unmount();
});

test.each([false, true])('a child page keeps a machine-qualified Stop, reconnecting %s', async reconnecting => {
  const f = await fixture('agents', { watch: true });
  await openSide(f, 'Harden token refresh');
  await openChild(f, 'Docs updater');
  if (reconnecting) await act(async () => f.host.simulateReconnect());
  const page = topConversation(f.view);
  const stop = page.getByRole('button', { name: 'Stop' });
  if (reconnecting) expect(stop).toBeDisabled();
  else expect(stop).not.toBeDisabled();
  await fireEvent.press(stop); await f.flush();
  if (reconnecting) expect(f.calls!.mock.calls.filter(([method]) => method === 'sessions.cancel')).toEqual([]);
  else expect(f.calls).toHaveBeenCalledWith('sessions.cancel', { sessionId: 'agent-docs-updater', runId: 'run-agent-docs-updater' }, expect.objectContaining({ env: 'a' }));
  expect(page.queryByTestId('live-composer')).not.toBeOnTheScreen();
  await f.view.unmount();
});

test('native approval, answer and Stop reach the machine and update the opened run', async () => {
  const f = await fixture('agents', { watch: true });
  await openSide(f, 'Review native agents');
  await fireEvent.press(f.view.getByRole('button', { name: /^Sub-agents,/ })); await sheetOpened();
  await fireEvent.press(f.view.getByRole('button', { name: /^Waiting reviewer,/ }));
  await fireEvent.press(f.view.getByRole('button', { name: 'Allow' })); await f.flush();
  expect(f.calls).toHaveBeenCalledWith('sessions.nativeAgents.approve', { sessionId: 'native-agent-parent', agentId: 'native-wait', executionId: 'exec-wait', requestId: 'native-approval', decision: 'allow' }, expect.objectContaining({ env: 'a' }));
  expect(f.view.queryByRole('button', { name: 'Allow' })).not.toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('button', { name: 'Focused' }));
  await fireEvent.press(f.view.getByRole('button', { name: 'Continue' })); await f.flush();
  expect(f.calls).toHaveBeenCalledWith('sessions.nativeAgents.answer', { sessionId: 'native-agent-parent', agentId: 'native-wait', executionId: 'exec-wait', requestId: 'native-question', reply: { kind: 'answered', answers: { scope: ['focused'] } } }, expect.objectContaining({ env: 'a' }));
  await leave(f.view.getByTestId('subagent-run'));
  await fireEvent.press(f.view.getByRole('button', { name: /^Sub-agents,/ })); await sheetOpened();
  await fireEvent.press(f.view.getByRole('button', { name: /^Background reviewer,/ })); await act(async () => settleSheets()); await navigationSettled();
  expect(f.view.getByText('Claude Code · Opus 5.5 · High')).toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('button', { name: 'Stop' })); await f.flush();
  expect(f.calls).toHaveBeenCalledWith('sessions.nativeAgents.stop', { sessionId: 'native-agent-parent', agentId: 'native-stop', executionId: 'exec-stop' }, expect.objectContaining({ env: 'a' }));
  expect(f.view.getAllByText('Stopped by you').length).toBeGreaterThan(0);
  expect(f.view.queryByRole('button', { name: 'Stop' })).not.toBeOnTheScreen();
  await f.view.unmount();
});

async function conversationAction(f: Awaited<ReturnType<typeof fixture>>, label: string) {
  await fireEvent.press(f.view.getByHintText('Opens conversation actions'));
  await sheetOpened();
  await fireEvent.press(f.view.getByRole('button', { name: label }));
  await act(async () => settleSheets());
}
async function attach(f: Awaited<ReturnType<typeof fixture>>, label: string) {
  await fireEvent.press(f.view.getByRole('button', { name: 'Attach' }));
  await sheetOpened();
  await fireEvent.press(f.view.getByRole('button', { name: label })); await f.flush();
}

test.each([false, true])('only newly arrived turns animate with Reduce Motion %s', async reduced => {
  jest.spyOn(AccessibilityInfo, 'isReduceMotionEnabled').mockResolvedValue(reduced);
  const f = await fixture('empty', { history: true });
  try {
    expect(f.view.getByText('Existing history')).toBeOnTheScreen();
    expect(f.view.queryAllByTestId(/^enter:/).filter(row => row.props.entering)).toHaveLength(0);
    await fireEvent.changeText(f.view.getByLabelText('Message Mini'), 'New arrival');
    await fireEvent.press(f.view.getByRole('button', { name: 'Send' })); await f.flush();
    const entered = f.view.queryAllByTestId(/^enter:/).filter(row => row.props.entering).map(row => row.props.testID);
    expect(entered).toHaveLength(reduced ? 0 : 2);
    await act(async () => f.scheduler.advance(120)); await f.flush();
    expect(f.view.queryAllByTestId(/^enter:/).filter(row => row.props.entering).map(row => row.props.testID)).toEqual(entered);
  } finally { await f.view.unmount(); }
});

test('J9.1 native Photos tiles and removal match the machine-qualified attachment sent', async () => {
  const f = await fixture();
  const photos = [0, 1].map(i => ({ uri: `file:///synthetic/photo${i}.png`, fileName: `photo${i}.png`, mimeType: 'image/png', fileSize: 24 }));
  jest.mocked(ImagePicker.launchImageLibraryAsync).mockResolvedValueOnce({ canceled: false, assets: photos } as never);
  jest.mocked(File).mockImplementation(() => ({ size: 24, open: () => ({ offset: 0, readBytes: () => new Uint8Array(24), close() {} }) }) as unknown as File);
  await attach(f, 'Photos');
  expect(f.view.getByRole('button', { name: 'Remove photo1.png' })).toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('button', { name: 'Remove photo0.png' }));
  await fireEvent.changeText(f.view.getByLabelText('Message Mini'), 'Look at this');
  const calls = jest.spyOn(f.host, 'call');
  await fireEvent.press(f.view.getByRole('button', { name: 'Send' })); await f.flush();
  expect(calls).toHaveBeenCalledWith('sessions.send', { sessionId: f.created.sessionId, text: 'Look at this', attachments: [expect.objectContaining({ name: 'photo1.png', mimeType: 'image/png', size: 24, blobId: expect.any(String) })] }, expect.objectContaining({ env: 'a' }));
  expect(f.runtime.drafts.read({ environmentId: 'a', sessionId: f.created.sessionId }).files).toEqual([]);
  expect(f.view.queryByRole('button', { name: 'Remove photo1.png' })).not.toBeOnTheScreen();
  await f.view.unmount();
});

test.each(['Photos', 'Files', 'Camera'])('J9.2 cancelling native %s preserves the live draft and its ready upload', async label => {
  const f = await fixture();
  jest.mocked(File).mockImplementation(() => ({ size: 1, open: () => ({ offset: 0, readBytes: () => new Uint8Array([1]), close() {} }) }) as unknown as File);
  jest.mocked(DocumentPicker.getDocumentAsync).mockResolvedValueOnce({ canceled: false, assets: [{ uri: 'file:///synthetic/kept.txt', name: 'kept.txt', mimeType: 'text/plain', size: 1 }] } as never);
  await attach(f, 'Files');
  await fireEvent.changeText(f.view.getByLabelText('Message Mini'), 'Keep me');
  const ref = { environmentId: 'a', sessionId: f.created.sessionId }, before = f.runtime.drafts.read(ref);
  expect(before.files[0].state).toBe('ready');
  await attach(f, label);
  expect(f.runtime.drafts.read(ref)).toBe(before);
  expect(f.view.getByLabelText('Message Mini')).toHaveDisplayValue('Keep me');
  expect(f.view.getByRole('button', { name: 'Remove kept.txt' })).toBeOnTheScreen();
  expect([...f.runtime.source.client.commands.getSnapshot().values()]).toEqual([]);
  await f.view.unmount();
});

test('J9.3 native camera denial offers system settings and other picker errors stay visible', async () => {
  const f = await fixture();
  jest.mocked(ImagePicker.requestCameraPermissionsAsync).mockResolvedValueOnce({ granted: false } as never);
  const settings = jest.spyOn(Linking, 'openSettings').mockResolvedValue();
  try {
    await attach(f, 'Camera');
    expect(f.view.getByText('Allow camera access in Settings')).toBeOnTheScreen();
    await fireEvent.press(f.view.getByRole('button', { name: 'Open Settings' }));
    expect(settings).toHaveBeenCalledTimes(1);
    expect(ImagePicker.launchCameraAsync).not.toHaveBeenCalled();
    jest.mocked(ImagePicker.launchCameraAsync).mockRejectedValueOnce(new Error('Camera is not available on simulator'));
    await attach(f, 'Camera');
    expect(f.view.getByText('Camera is not available on simulator')).toBeOnTheScreen();
    expect(f.view.queryByRole('button', { name: 'Open Settings' })).not.toBeOnTheScreen();
  } finally { await f.view.unmount(); }
});

test('J9.8 Message actions Copy and Share use the whole message', async () => {
  const f = await fixture();
  const text = 'Copy this entire message. '.repeat(80).trim();
  await fireEvent.changeText(f.view.getByLabelText('Message Mini'), text);
  await fireEvent.press(f.view.getByRole('button', { name: 'Send' })); await f.flush();
  const share = jest.spyOn(Share, 'share').mockResolvedValue({ action: Share.sharedAction });
  for (const action of ['Copy', 'Share']) {
    await fireEvent(f.view.getByText(text), 'accessibilityAction', { nativeEvent: { actionName: 'menu' } });
    await act(async () => jest.advanceTimersByTime(40)); await act(async () => settleSheets());
    await fireEvent.press(f.view.getByRole('button', { name: action })); await f.flush();
  }
  expect(Clipboard.setStringAsync).toHaveBeenCalledWith(text);
  expect(share).toHaveBeenCalledWith({ message: text });
  expect(f.view.getByText('Copied')).toBeOnTheScreen();
  await f.view.unmount();
});

// Defects (owner, 2026-10-30 screenshot): the empty composer sits in two rows (a larger text size read as a wrapped
// line), typing keeps the narrow one-row field, or a sent message leaves the two rows behind.
test('the composer is one row while empty, two rows with a draft, and one row again once the draft is sent', async () => {
  const f = await fixture();
  const input = () => f.view.getByTestId('composer-input');
  expect(input()).toHaveStyle({ marginBottom: 8, marginLeft: 38 });
  await fireEvent.changeText(f.view.getByLabelText('Message Mini'), 'Hi');
  expect(input()).toHaveStyle({ marginBottom: 46, marginLeft: 0 });
  // A height left to the text would grow at once: the height is on its wrapper, animated from the measured copy.
  expect(StyleSheet.flatten(f.view.getByLabelText('Message Mini').props.style).height).toBeUndefined();
  await fireEvent.press(f.view.getByRole('button', { name: 'Send' })); await f.flush();
  expect(f.view.getByLabelText('Message Mini').props.value).toBe('');
  expect(input()).toHaveStyle({ marginBottom: 8, marginLeft: 38 });
  await f.view.unmount();
});

test('an onboarded machine opens its home chat directly and sends through it, without fixture settings', async () => {
  const f = await fixture();
  expect(f.view.queryByRole('button', { name: /^Machine:/ })).not.toBeOnTheScreen();
  await fireEvent.changeText(f.view.getByLabelText('Message Mini'), 'Say hello');
  const calls = jest.spyOn(f.host, 'call');
  await fireEvent(f.view.getByLabelText('Message Mini'), 'submitEditing', { nativeEvent: { isComposing: true } });
  expect(calls).not.toHaveBeenCalled();
  await fireEvent.press(f.view.getByRole('button', { name: 'Send' })); await f.flush();
  expect(calls).toHaveBeenCalledWith('sessions.send', expect.objectContaining({ text: 'Say hello' }), expect.objectContaining({ env: 'a' }));
  expect([...f.runtime.source.client.commands.getSnapshot().values()]).toEqual([expect.objectContaining({ kind: 'accepted' })]);
  expect(f.view.getByText('Say hello')).toBeOnTheScreen();
  expect(f.view.queryByText('Memory')).not.toBeOnTheScreen();
  expect(f.view.queryByText('New side chat')).not.toBeOnTheScreen();
  await f.view.unmount();
});

test('lost receipt preserves the draft, explicit retry keeps the command ID, and a newer draft survives the old receipt', async () => {
  const f = await fixture();
  const actual = f.host.call.bind(f.host); let dropped = false;
  const calls = jest.spyOn(f.host, 'call').mockImplementation((async (method, params, options) => {
    const value = await actual(method, params, options);
    if (method === 'sessions.send' && !dropped) { dropped = true; throw new HostError('Synthetic lost receipt', { kind: 'disconnected', uncertain: true }); }
    return value;
  }) as typeof f.host.call);
  await fireEvent.changeText(f.view.getByLabelText('Message Mini'), 'Only once');
  await fireEvent.press(f.view.getByRole('button', { name: 'Send' })); await f.flush();
  expect(f.view.getByLabelText('Message Mini')).toHaveDisplayValue('Only once');
  expect(f.view.getByText('Outcome unknown. Retry uses the same command.')).toBeOnTheScreen();
  await fireEvent.changeText(f.view.getByLabelText('Message Mini'), 'Newer draft');
  await fireEvent.press(f.view.getByRole('button', { name: 'Retry same command' })); await f.flush();
  const sends = calls.mock.calls.filter(([method]) => method === 'sessions.send');
  expect(sends).toHaveLength(2); expect(sends[0][2]?.commandId).toBe(sends[1][2]?.commandId);
  expect(f.view.getAllByText('Only once')).toHaveLength(1);
  expect(f.view.getByLabelText('Message Mini')).toHaveDisplayValue('Newer draft');
  await f.view.unmount();
});

test('the home chat offers no archive, and an ordinary conversation still does', async () => {
  const f = await fixture();
  await fireEvent.press(f.view.getByRole('button', { name: 'Conversation actions' })); await sheetOpened();
  expect(f.view.queryByRole('button', { name: 'Stop all' })).not.toBeOnTheScreen();
  expect(f.view.queryByRole('button', { name: 'Archive' })).not.toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('button', { name: 'Close' })); await act(async () => settleSheets());
  await openSide(f, 'Real conversation');
  await fireEvent.press(f.view.getByHintText('Opens conversation actions')); await sheetOpened();
  expect(f.view.getByRole('button', { name: 'Archive' })).toBeOnTheScreen();
  await f.view.unmount();
});

test('touching a side chat starts its feed, and its page opens on that same feed', async () => {
  const f = await fixture();
  const subscribe = jest.spyOn(f.host, 'subscribe');
  const opened = () => subscribe.mock.calls.filter(([topic, params]) => topic === 'session' && (params as { sessionId: string }).sessionId === f.side.sessionId);
  await fireEvent.press(f.view.getByLabelText(/^Side chats,/)); await sheetOpened();
  const row = f.view.getByRole('button', { name: /^Real conversation, / });
  expect(opened()).toHaveLength(0);
  await fireEvent(row, 'pressIn');
  expect(opened()).toHaveLength(1);
  await fireEvent(row, 'pressOut');
  await fireEvent.press(row); await act(async () => settleSheets()); await f.flush();
  await navigationSettled();
  expect(topConversation(f.view).getByText('Real conversation')).toBeOnTheScreen();
  expect(opened()).toHaveLength(1);
  await f.view.unmount();
});

test('finished children remain visible, attached pages have no composer, and ordinary side pages can compose', async () => {
  jest.useFakeTimers();
  const f = await fixture('agents');
  await fireEvent.press(f.view.getByLabelText(/^Side chats,/)); await sheetOpened();
  expect(f.view.getByRole('button', { name: /^Harden token refresh, Synthetic Mac,/ })).toBeOnTheScreen();
  expect(f.view.queryByRole('button', { name: 'Token fixer' })).not.toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('button', { name: 'Close' })); await act(async () => settleSheets());
  await openSide(f, 'Harden token refresh');
  expect(f.view.queryByRole('button', { name: 'Token fixer' })).not.toBeOnTheScreen();
  await openChild(f, 'Token fixer');
  const page = topConversation(f.view);
  expect(page.getByText('Token refresh now retries once on a 401; the race is fixed.')).toBeOnTheScreen();
  expect(page.queryByTestId('live-composer')).not.toBeOnTheScreen();
  await fireEvent.press(f.view.getAllByRole('button', { name: 'Back to Mini' }).at(-1)!);
  await act(async () => jest.advanceTimersByTime(1000));
  await openSide(f, 'Real conversation');
  expect(f.view.getByLabelText('Message')).toBeOnTheScreen();
  await f.view.unmount(); jest.useRealTimers();
});

test('Files picker waits for sheet dismissal; upload retry stays on its captured machine and refused send keeps the attachment', async () => {
  jest.useFakeTimers();
  const f = await fixture();
  jest.mocked(File).mockImplementation(() => ({ size: 3, open: () => ({ offset: 0, readBytes: () => new Uint8Array([1, 2, 3]), close() {} }) }) as unknown as File);
  jest.mocked(DocumentPicker.getDocumentAsync).mockResolvedValueOnce({ canceled: false, assets: [{ uri: 'synthetic:file', name: 'draft.txt', mimeType: 'text/plain', size: 3, lastModified: 0 }] });
  const actual = f.host.call.bind(f.host); let failUpload = true;
  const calls = jest.spyOn(f.host, 'call').mockImplementation((async (method, params, options) => {
    if (method === 'blobs.upload' && failUpload) { failUpload = false; throw new Error('Synthetic disk full'); }
    if (method === 'sessions.send') throw new Error('Synthetic send refused');
    return actual(method, params, options);
  }) as typeof f.host.call);
  await fireEvent.press(f.view.getByRole('button', { name: 'Attach' }));
  await act(async () => jest.advanceTimersByTime(40));
  await act(async () => settleSheets());
  const sheet = presentedSheets().at(-1)!;
  sheet.dismiss.mockImplementationOnce(() => {});
  await fireEvent.press(f.view.getByRole('button', { name: 'Files' }));
  expect(DocumentPicker.getDocumentAsync).not.toHaveBeenCalled();
  await act(async () => sheet.dismiss()); await f.flush();
  expect(f.view.getByRole('button', { name: 'Retry draft.txt: Synthetic disk full' })).toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('button', { name: 'Retry draft.txt: Synthetic disk full' })); await f.flush();
  expect(f.runtime.drafts.read({ environmentId: 'a', sessionId: f.created.sessionId }).files).toEqual([expect.objectContaining({ state: 'ready', file: expect.objectContaining({ name: 'draft.txt' }) })]);
  await fireEvent.press(f.view.getByRole('button', { name: 'Send' })); await f.flush();
  expect(f.view.getByText('Synthetic send refused')).toBeOnTheScreen();
  expect(f.view.getByRole('button', { name: 'Remove draft.txt' })).toBeOnTheScreen();
  expect(f.runtime.drafts.read({ environmentId: 'a', sessionId: f.created.sessionId }).files[0].state).toBe('ready');
  expect(calls.mock.calls.filter(([method]) => method === 'blobs.upload').every(([, , options]) => options?.env === 'a')).toBe(true);
  expect(calls.mock.calls.find(([method]) => method === 'sessions.send')?.[1]).toMatchObject({ attachments: [{ name: 'draft.txt', blobId: expect.any(String) }] });
  await f.view.unmount(); jest.useRealTimers();
});

test('a child approval targets its real run; parent archive uses one command and cascades in the daemon model', async () => {
  jest.useFakeTimers();
  const f = await fixture('agents');
  await openSide(f, 'Harden token refresh');
  await openChild(f, 'Docs updater');
  await act(async () => jest.advanceTimersByTime(1000));
  const calls = jest.spyOn(f.host, 'call');
  const allow = f.view.getByRole('button', { name: 'Allow' });
  for (let ancestor = allow.parent; ancestor; ancestor = ancestor.parent) {
    if (ancestor.type === 'View') expect(ancestor.props.accessible).not.toBe(true);
  }
  await fireEvent.press(allow); await f.flush();
  expect(calls).toHaveBeenCalledWith('sessions.approve', { sessionId: 'agent-docs-updater', runId: 'run-agent-docs-updater', requestId: 'agent-docs-updater/approval', decision: 'allow' }, expect.objectContaining({ env: 'a' }));
  expect(f.view.queryByRole('button', { name: 'Allow' })).not.toBeOnTheScreen();
  await fireEvent.press(f.view.getAllByRole('button', { name: 'Back to Mini' }).at(-1)!); await act(async () => jest.advanceTimersByTime(1000));
  await openSide(f, 'Harden token refresh');
  await conversationAction(f, 'Archive');
  await act(async () => jest.advanceTimersByTime(250));
  expect(f.view.getByText('This also archives its attached descendants.')).toBeOnTheScreen();
  await fireEvent.press(f.view.getAllByRole('button', { name: 'Archive' }).at(-1)!);
  await act(async () => jest.advanceTimersByTime(250)); await f.flush();
  // The child still works, so the machine refuses and the phone asks before stopping it (D371).
  expect(f.view.getByText(STOP_AND_ARCHIVE.body)).toBeOnTheScreen();
  await fireEvent.press(f.view.getAllByRole('button', { name: STOP_AND_ARCHIVE.yes }).at(-1)!);
  await act(async () => jest.advanceTimersByTime(250)); await f.flush();
  const archives = calls.mock.calls.filter(([method, params]) => method === 'sessions.update' && 'archived' in params && params.archived);
  expect(archives.map(([, params]) => (params as { stopWorking?: boolean }).stopWorking)).toEqual([undefined, true]);
  const index = f.runtime.source.client.indexes.acquire('a');
  expect(index.getSnapshot().rows.filter(row => row.id === 'agent-parent' || row.parentSessionId === 'agent-parent').every(row => row.archived)).toBe(true);
  index.release(); await navigationSettled();
  expect(f.view.getByLabelText('Message Mini')).toBeOnTheScreen();
  await f.view.unmount();
});

test('busy sends follow the machine setting and keep queued text visible; Stop uses the captured run', async () => {
  jest.useFakeTimers();
  const f = await fixture();
  const calls = jest.spyOn(f.host, 'call');
  await fireEvent.changeText(f.view.getByLabelText('Message Mini'), 'Start working');
  await fireEvent.press(f.view.getByRole('button', { name: 'Send' })); await f.flush();
  await fireEvent.changeText(f.view.getByLabelText('Message Mini'), 'Steer this');
  await fireEvent.press(f.view.getByRole('button', { name: 'Send' })); await f.flush();
  expect(calls).toHaveBeenCalledWith('sessions.steer', expect.objectContaining({ sessionId: f.created.sessionId, text: 'Steer this' }), expect.objectContaining({ env: 'a' }));
  await act(async () => { await f.host.call('settings.set', { key: 'sessions.followUpBehavior', value: 'queue' }); }); await f.flush();
  await fireEvent.changeText(f.view.getByLabelText('Message Mini'), 'Queue this');
  await fireEvent.press(f.view.getByRole('button', { name: 'Send' })); await f.flush();
  expect(calls).toHaveBeenCalledWith('sessions.queue', expect.objectContaining({ text: 'Queue this' }), expect.objectContaining({ env: 'a' }));
  expect(f.view.getByText('Queue this')).toBeOnTheScreen();
  expect(f.view.getByText('Queued')).toBeOnTheScreen();
  // Plan 2026-10-26-minibot-polish, task 2.2. Defects: Stop hides Send while text is typed, Stop
  // still asks first, or it cancels by the session's raw run id instead of the running turn's.
  await fireEvent.changeText(f.view.getByLabelText('Message Mini'), 'Typed while busy');
  expect(f.view.getByRole('button', { name: 'Send' })).toBeOnTheScreen();
  expect(f.view.queryByRole('button', { name: 'Stop' })).not.toBeOnTheScreen();
  await fireEvent.changeText(f.view.getByLabelText('Message Mini'), '');
  expect(f.view.queryByRole('button', { name: 'Send' })).not.toBeOnTheScreen();
  const lease = f.runtime.source.client.sessions.acquire({ environmentId: 'a', sessionId: f.created.sessionId }, { view: 'chat', retention: 'transient' }), current = lease.getSnapshot(); lease.release();
  const running = current.kind === 'live' ? activeRun(current.value) : undefined;
  expect(running).toEqual(expect.any(String));
  await fireEvent.press(f.view.getByRole('button', { name: 'Stop' })); await f.flush();
  expect(presentedSheets()).toEqual([]);
  expect(calls.mock.calls.filter(([method]) => method === 'sessions.cancel')).toEqual([['sessions.cancel', { sessionId: f.created.sessionId, runId: running }, expect.objectContaining({ env: 'a' })]]);
  await f.view.unmount();
});

test('attached work has no Stop all action or confirmation', async () => {
  jest.useFakeTimers();
  const f = await fixture('agents');
  await openSide(f, 'Harden token refresh');
  const calls = jest.spyOn(f.host, 'call');
  await fireEvent.press(f.view.getByHintText('Opens conversation actions')); await sheetOpened();
  expect(f.view.queryByRole('button', { name: 'Stop all' })).not.toBeOnTheScreen();
  expect(f.view.queryByText('Stop all work?')).not.toBeOnTheScreen();
  expect(calls.mock.calls.filter(([method]) => method === 'sessions.cancel')).toEqual([]);
  await f.view.unmount();
});

test('restoring an archived side conversation sends one unarchive on its machine', async () => {
  jest.useFakeTimers();
  const f = await fixture();
  await archiveWithMessage(f, f.side.sessionId);
  const calls = jest.spyOn(f.host, 'call');
  await settings(f, 'Chats');
  await archivedActions(f, 'Real conversation');
  await fireEvent.press(f.view.getByRole('button', { name: 'Restore' })); await act(async () => settleSheets()); await f.flush();
  expect(calls.mock.calls.filter(([method]) => method === 'sessions.update')).toEqual([['sessions.update', { sessionId: f.side.sessionId, projectId: f.project.id, archived: false }, expect.objectContaining({ env: 'a' })]]);
  await f.view.unmount();
});

test('sent and generated photos download their blob from the conversation machine, never a foreign file URI', async () => {
  jest.useFakeTimers();
  const f = await fixture('agents');
  await openSide(f, 'Polish the session sidebar');
  expect(f.view.getAllByText('Stopped by you.')).toHaveLength(1);
  const calls = jest.spyOn(f.host, 'call');
  expect(f.view.getAllByRole('button', { name: 'View sidebar.png' })).toHaveLength(2);
  await fireEvent.press(f.view.getAllByRole('button', { name: 'View sidebar.png' })[0]); await act(async () => jest.advanceTimersByTime(1000)); await f.flush();
  expect(calls).toHaveBeenCalledWith('blobs.read', expect.objectContaining({ id: '00000000-0000-4000-8000-000000000001' }), expect.objectContaining({ env: 'a' }));
  expect(f.view.getByLabelText('sidebar.png').props.source.uri).toMatch(/^data:image\/png;base64,/);
  await fireEvent.press(f.view.getByRole('button', { name: 'Close photo' })); await act(async () => jest.advanceTimersByTime(1000));
  await fireEvent.press(f.view.getAllByRole('button', { name: 'View sidebar.png' }).at(-1)!); await act(async () => jest.advanceTimersByTime(1000)); await f.flush();
  expect(f.view.getByLabelText('sidebar.png').props.source.uri).not.toMatch(/^file:/);
  await f.view.unmount();
});

test('an unconfirmed refresh never implies zero usage and releases its watches on source teardown', async () => {
  jest.useFakeTimers();
  const f = await fixture(), actual = f.runtime.machines.subscribe.bind(f.runtime.machines), close = jest.fn();
  const callbacks = new Map<AccountProvider, SubscriptionHandlers<'accounts'>>();
  jest.spyOn(f.runtime.machines, 'subscribe').mockImplementation(((topic, params, handlers, env, options) => {
    if (topic !== 'accounts') return actual(topic, params, handlers, env, options);
    const { provider } = params as AccountsTopicParams;
    const account = handlers as SubscriptionHandlers<'accounts'>;
    callbacks.set(provider, account);
    const snapshot: AccountsSnapshot = {
      accounts: [{ id: `uncertain-${provider}`, provider, kind: 'oauth', identityKey: `synthetic-${provider}`, status: 'uncertain', placeIds: [], pooled: true, createdAt: 0 }],
      places: [], manager: { status: 'unmanaged' },
    };
    account.snapshot(snapshot, 'synthetic');
    return { close: () => close(provider), restart() {}, input() {} };
  }) as typeof f.runtime.machines.subscribe);
  await settings(f, 'Accounts');
  expect(f.view.getAllByText('Refresh unconfirmed').length).toBeGreaterThan(0);
  expect(f.view.queryByText('0%')).not.toBeOnTheScreen();
  await act(async () => callbacks.get('claude')?.end?.('environment_offline'));
  expect(f.view.getByText('Synthetic Mac is offline')).toBeOnTheScreen();
  expect(f.view.queryByText('0%')).not.toBeOnTheScreen();
  await f.view.unmount();
  expect(close.mock.calls.map(([provider]) => provider).sort()).toEqual(['antigravity', 'claude', 'codex', 'opencode']);
});

test('a stale child approval refreshes the session even when the resolving event was lost', async () => {
  jest.useFakeTimers();
  const f = await fixture('agents'), actual = f.runtime.machines.subscribe.bind(f.runtime.machines);
  jest.spyOn(f.runtime.machines, 'subscribe').mockImplementation(((topic, params, handlers, env, options) => {
    if (topic !== 'session') return actual(topic, params, handlers, env, options);
    return actual('session', params as import('@minicode/host').TopicParams<'session'>, { ...handlers as SubscriptionHandlers<'session'>, event() {} }, env, options);
  }) as typeof f.runtime.machines.subscribe);
  await openSide(f, 'Harden token refresh');
  await openChild(f, 'Docs updater');
  await act(async () => { await f.host.call('sessions.approve', { sessionId: 'agent-docs-updater', runId: 'run-agent-docs-updater', requestId: 'agent-docs-updater/approval', decision: 'allow' }); });
  expect(f.view.getByRole('button', { name: 'Allow' })).toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('button', { name: 'Allow' })); await f.flush();
  expect(f.view.queryByRole('button', { name: 'Allow' })).not.toBeOnTheScreen();
  await f.view.unmount();
});

test('a nested child question submits the actual answer and run without exposing a child composer', async () => {
  jest.useFakeTimers();
  const f = await fixture('agents');
  await openSide(f, 'Harden token refresh');
  await openChild(f, 'Token fixer');
  await openChild(f, 'Fixture builder');
  const calls = jest.spyOn(f.host, 'call');
  await fireEvent.press(f.view.getByRole('button', { name: 'JSON files' }));
  await fireEvent.press(f.view.getByRole('button', { name: 'Continue' })); await f.flush();
  expect(calls).toHaveBeenCalledWith('sessions.answer', { sessionId: 'agent-fixture-builder', runId: 'run-agent-fixture-builder', requestId: 'agent-fixture-builder/question', reply: { kind: 'answered', answers: { format: ['json'] } } }, expect.objectContaining({ env: 'a' }));
  expect(topConversation(f.view).queryByTestId('live-composer')).not.toBeOnTheScreen();
  await f.view.unmount();
});

test('an uncertain archive deletion keeps its captured retry visible after the row disappears', async () => {
  jest.useFakeTimers();
  const f = await fixture();
  await archiveWithMessage(f, f.side.sessionId);
  await settings(f, 'Chats');
  const actual = f.host.call.bind(f.host); let dropped = false;
  const calls = jest.spyOn(f.host, 'call').mockImplementation((async (method, params, options) => {
    const result = await actual(method, params, options);
    if (method === 'sessions.delete' && !dropped) { dropped = true; throw new HostError('Synthetic lost delete receipt', { kind: 'disconnected', uncertain: true }); }
    return result;
  }) as typeof f.host.call);
  await archivedActions(f, 'Real conversation');
  await fireEvent.press(f.view.getByRole('button', { name: 'Delete' })); await act(async () => jest.advanceTimersByTime(250));
  await fireEvent.press(f.view.getAllByRole('button', { name: 'Delete' }).at(-1)!); await act(async () => jest.advanceTimersByTime(250)); await f.flush();
  expect(f.view.getByText('Outcome unknown. Retry uses the same command.')).toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('button', { name: 'Retry same command' })); await f.flush();
  const removed = calls.mock.calls.filter(([method]) => method === 'sessions.delete');
  expect(removed).toHaveLength(2); expect(removed[0][2]?.commandId).toBe(removed[1][2]?.commandId);
  expect(f.view.queryByRole('button', { name: 'Retry same command' })).not.toBeOnTheScreen();
  await f.view.unmount();
});

// Owner: a person restores side chats, and sub-agents come back through the home session's CLI.
// Defect: an archived sub-agent reaches the list, or deleting its parent sends one delete per child.
test('the restore list holds the side chat without its sub-agents, and its delete takes them', async () => {
  jest.useFakeTimers();
  const f = await fixture('agents');
  await act(async () => { await f.host.call('sessions.update', { sessionId: 'agent-parent', projectId: 'project-atlas', archived: true, stopWorking: true }); }); await f.flush();
  await settings(f, 'Chats');
  expect(f.view.getAllByText(/^(Harden token refresh|Test writer|Token fixer|Docs updater|Fixture builder)$/).map(node => node.props.children)).toEqual(['Harden token refresh']);
  const calls = jest.spyOn(f.host, 'call');
  await fireEvent.press(f.view.getByRole('button', { name: 'Delete all on Synthetic Mac' }));
  await act(async () => jest.advanceTimersByTime(250));
  await fireEvent.press(f.view.getByRole('button', { name: 'Delete all' }));
  await act(async () => jest.advanceTimersByTime(250)); await f.flush();
  const deleted = calls.mock.calls.filter(([method]) => method === 'sessions.delete').map(([, params]) => (params as { sessionId: string }).sessionId);
  expect(deleted).toContain('agent-parent');
  for (const child of ['agent-token-fixer', 'agent-fixture-builder', 'agent-docs-updater', 'agent-test-writer']) expect(deleted).not.toContain(child);
  await f.view.unmount();
});
test('a reconnecting machine keeps archive actions read-only and sends nothing from them', async () => {
  jest.useFakeTimers();
  const f = await fixture();
  const second = await f.host.call('sessions.create', { projectId: f.project.id, harness: 'claude', model: 'claude:sonnet-5', runtimeMode: 'supervised' });
  await archiveWithMessage(f, second.sessionId, 'Second conversation');
  await archiveWithMessage(f, f.side.sessionId);
  await settings(f, 'Chats');
  const calls = jest.spyOn(f.host, 'call');
  await act(async () => { f.host.simulateReconnect(); });
  expect(f.view.getByText('Offline · read-only')).toBeOnTheScreen();
  expect(f.view.getByRole('button', { name: 'Delete all on Synthetic Mac' })).toBeDisabled();
  await fireEvent.press(f.view.getByRole('button', { name: 'Delete all on Synthetic Mac' }));
  await archivedActions(f, 'Real conversation');
  for (const button of f.view.getAllByRole('button', { name: /^(Restore|Delete)$/ })) {
    expect(button).toBeDisabled();
    await fireEvent.press(button);
  }
  await act(async () => jest.advanceTimersByTime(250));
  expect(calls.mock.calls.filter(([method]) => method === 'sessions.update' || method === 'sessions.delete')).toEqual([]);
  await f.view.unmount();
});
test('a reconnecting machine disables a child approval and sends nothing from it', async () => {
  jest.useFakeTimers();
  const f = await fixture('agents');
  await openSide(f, 'Harden token refresh');
  await openChild(f, 'Docs updater');
  await act(async () => jest.advanceTimersByTime(1000));
  const calls = jest.spyOn(f.host, 'call');
  await act(async () => { f.host.simulateReconnect(); });
  expect(f.view.getByRole('button', { name: 'Allow' })).toBeDisabled();
  await fireEvent.press(f.view.getByRole('button', { name: 'Allow' }));
  expect(calls.mock.calls.filter(([method]) => method === 'sessions.approve')).toEqual([]);
  await f.view.unmount();
});
test('an uncertain side archive keeps its same-ID retry on Home after the archived conversation leaves', async () => {
  jest.useFakeTimers();
  const f = await fixture();
  await openSide(f, 'Real conversation');
  const actual = f.host.call.bind(f.host); let dropped = false;
  const calls = jest.spyOn(f.host, 'call').mockImplementation((async (method, params, options) => {
    const result = await actual(method, params, options);
    if (method === 'sessions.update' && 'archived' in params && !dropped) { dropped = true; throw new HostError('Synthetic lost archive receipt', { kind: 'disconnected', uncertain: true }); }
    return result;
  }) as typeof f.host.call);
  await conversationAction(f, 'Archive'); await act(async () => jest.advanceTimersByTime(250));
  await fireEvent.press(f.view.getAllByRole('button', { name: 'Archive' }).at(-1)!); await act(async () => jest.advanceTimersByTime(250)); await f.flush(); await navigationSettled();
  expect(f.view.getByLabelText('Message Mini')).toBeOnTheScreen();
  expect(f.view.getByText('Synthetic Mac · Archive')).toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('button', { name: 'Retry same command' })); await f.flush();
  const archives = calls.mock.calls.filter(([method, params]) => method === 'sessions.update' && 'archived' in params);
  expect(archives).toHaveLength(2); expect(archives[0][2]?.commandId).toBe(archives[1][2]?.commandId);
  expect(f.view.queryByLabelText('Unconfirmed actions')).not.toBeOnTheScreen();
  await f.view.unmount();
});
test('a delete confirmed after a reconnect but before the archive list refreshes sends nothing', async () => {
  jest.useFakeTimers();
  const f = await fixture();
  await archiveWithMessage(f, f.side.sessionId);
  await settings(f, 'Chats');
  const calls = jest.spyOn(f.host, 'call');
  await archivedActions(f, 'Real conversation');
  await fireEvent.press(f.view.getByRole('button', { name: 'Delete' })); await act(async () => jest.advanceTimersByTime(250));
  const schedule = f.scheduler.setTimeout, held: (() => void)[] = [];
  await act(async () => {
    f.host.simulateReconnect();
    f.scheduler.setTimeout = (fn) => { held.push(fn); return () => {}; };
    f.scheduler.advance(0);
  });
  expect(f.host.status.kind).toBe('open');
  await fireEvent.press(f.view.getAllByRole('button', { name: 'Delete' }).at(-1)!); await act(async () => jest.advanceTimersByTime(250));
  expect(calls.mock.calls.filter(([method]) => method === 'sessions.delete')).toEqual([]);
  expect(f.view.getByText('Archived conversations changed. Nothing was sent for them; review the list and try again.')).toBeTruthy();
  f.scheduler.setTimeout = schedule;
  await act(async () => { for (const fn of held) fn(); f.scheduler.advance(0); }); await f.flush();
  await archivedActions(f, 'Real conversation');
  await fireEvent.press(f.view.getByRole('button', { name: 'Delete' })); await act(async () => jest.advanceTimersByTime(250));
  await fireEvent.press(f.view.getAllByRole('button', { name: 'Delete' }).at(-1)!); await act(async () => jest.advanceTimersByTime(250));
  expect(calls.mock.calls.filter(([method]) => method === 'sessions.delete')).toHaveLength(1);
  await f.view.unmount();
});
test('a fresh machine onboards with one ensure, configures only a changed agent, and lands in the named chat', async () => {
  const f = await fixture('empty', { onboarded: false, watch: true });
  const calls = f.calls!;
  expect(calls.mock.calls.filter(([method]) => method === 'minibot.home.ensure')).toEqual([['minibot.home.ensure', { harness: 'claude', model: 'claude:opus-5-5', modelSettings: { effort: 'high' }, runtimeMode: 'supervised' }, expect.objectContaining({ env: 'a' })]]);
  expect(f.view.getAllByText('Set up Mini on Synthetic Mac').length).toBeGreaterThan(0);
  expect(f.view.getByText('1 of 3 · Agent')).toBeOnTheScreen();
  await act(async () => { await f.host.call('settings.set', { key: 'models.defaults', value: { defaultHarness: 'codex' } }); });
  await f.flush();
  expect(f.view.getByRole('radio', { name: 'Claude Code' })).toBeChecked();
  expect(f.view.getByRole('radio', { name: 'Claude Opus 5.5' })).toBeChecked();
  await fireEvent.press(f.view.getByRole('radio', { name: 'Codex' }));
  expect(f.view.getByRole('radio', { name: 'GPT-5.4' })).toBeChecked();
  await fireEvent.press(f.view.getByRole('button', { name: 'Next' })); await f.flush();
  expect(f.view.getByText('2 of 3 · Name')).toBeOnTheScreen();
  await fireEvent.changeText(f.view.getByLabelText('Name'), ' ');
  expect(f.view.getByRole('button', { name: 'Next' })).toBeDisabled();
  await fireEvent.changeText(f.view.getByLabelText('Name'), 'Atlas');
  await fireEvent.press(f.view.getByRole('button', { name: 'Next' })); await f.flush();
  expect(f.view.getByText('3 of 3 · Look')).toBeOnTheScreen();
  expect(f.view.getAllByText('How should Atlas look?').length).toBeGreaterThan(0);
  await fireEvent.press(f.view.getByRole('radio', { name: 'Brief' }));
  await fireEvent.press(f.view.getByRole('button', { name: 'Done' })); await f.flush(); await f.flush();
  const lease = f.runtime.source.home('a'), state = lease.getSnapshot(); lease.release();
  const home = state.kind === 'live' && state.value.kind === 'ready' ? state.value.home.sessionId : 'not ready';
  expect(calls.mock.calls.filter(([method]) => method === 'sessions.configure').map(([, params]) => params)).toEqual([{ sessionId: home, harness: 'codex', model: 'codex:gpt-5.4', modelSettings: {}, runtimeMode: 'supervised' }]);
  expect(calls.mock.calls.filter(([method]) => method === 'minibot.profile.update').map(([, params]) => params)).toEqual([{ name: 'Atlas', shape: 'squircle', color: '#3EF0B1', tone: 'brief', onboarded: true }]);
  expect(calls.mock.calls.filter(([method]) => method === 'minibot.home.ensure')).toHaveLength(1);
  expect(f.view.getByLabelText('Message Atlas')).toBeOnTheScreen();
  expect(f.view.getByText('Say hi to Atlas')).toBeOnTheScreen();
  expect(f.view.getByRole('button', { name: 'Model: GPT-5.4' })).toBeOnTheScreen();
  expect(f.view.getAllByText(/GPT/)).toHaveLength(1);
  expect(f.view.getByText('Switched to Codex by you')).toBeOnTheScreen();
  expect(f.view.getByRole('button', { name: 'Settings' })).toHaveTextContent(/^Atlas/);
  await f.view.unmount();
});

test('a machine without an agent CLI says so, ensures nothing and offers no way past the agent step', async () => {
  const f = await fixture('empty', { onboarded: false, noAgents: true });
  expect(f.view.getByText('No models available')).toBeOnTheScreen();
  expect(f.view.getByRole('button', { name: 'Retry' })).toBeOnTheScreen();
  expect(f.view.queryByRole('button', { name: 'Next' })).not.toBeOnTheScreen();
  expect(f.calls!.mock.calls.filter(([method]) => method === 'minibot.home.ensure')).toEqual([]);
  await f.view.unmount();
});

test('a new side chat starts an ordinary session in the home project with the home agent, hands its feed to the screen before it mounts and opens on it', async () => {
  const f = await fixture('empty', { watch: true });
  await fireEvent.press(f.view.getByLabelText(/^Side chats,/)); await sheetOpened();
  await fireEvent.press(f.view.getByRole('button', { name: 'New side chat' })); await act(async () => settleSheets()); await sheetOpened();
  await f.flush();
  expect(f.view.queryByText("Bring this thread's context")).not.toBeOnTheScreen();
  await fireEvent.changeText(f.view.getByLabelText('What should it do?'), 'Compare the two flights');
  const subscribe = jest.spyOn(f.host, 'subscribe'), holdOpen = jest.spyOn(f.runtime.source, 'holdOpen');
  const newFeeds = () => subscribe.mock.calls.flatMap(([topic, params], at) => topic === 'session' && ![f.home!.sessionId, f.side.sessionId].includes((params as { sessionId: string }).sessionId) ? [{ sessionId: (params as { sessionId: string }).sessionId, order: subscribe.mock.invocationCallOrder[at]! }] : []);
  await fireEvent.press(f.view.getByRole('button', { name: 'Start side chat' })); await f.flush();
  await act(async () => settleSheets()); await f.flush(); await navigationSettled();
  expect(newFeeds()).toHaveLength(1);
  const [{ sessionId, order }] = newFeeds() as [{ sessionId: string; order: number }];
  expect(holdOpen).toHaveBeenCalledWith('side', { environmentId: 'a', sessionId });
  expect(holdOpen.mock.invocationCallOrder[holdOpen.mock.calls.findIndex(([, ref]) => ref.sessionId === sessionId)]).toBeLessThan(order);
  const created = f.calls!.mock.calls.filter(([method]) => method === 'sessions.create');
  expect(created).toEqual([['sessions.create', { projectId: f.home!.projectId, harness: 'claude', model: 'claude:opus-5-5', modelSettings: { effort: 'high' }, runtimeMode: 'supervised', initialMessage: { text: 'Compare the two flights' } }, expect.objectContaining({ env: 'a', commandId: expect.any(String) })]]);
  expect(f.view.getAllByText('Compare the two flights')).toHaveLength(2);
  expect(f.view.getByRole('button', { name: 'Back to Mini' })).toBeOnTheScreen();
  await f.view.unmount();
});

test('a side chat whose create receipt arrives after its sheet was closed opens nothing and leaves no feed running', async () => {
  const f = await fixture('empty', { watch: true });
  let answer: (() => void) | undefined;
  f.calls!.mockImplementation((async (method, params, options) => {
    if (method !== 'sessions.create') return f.actual(method, params, options);
    await new Promise<void>(resolve => { answer = resolve; });
    return f.actual(method, params, options);
  }) as typeof f.host.call);
  const subscribe = f.host.subscribe.bind(f.host), running = new Map<string, number>();
  jest.spyOn(f.host, 'subscribe').mockImplementation(((topic, params, handlers, options) => {
    const handle = subscribe(topic, params, handlers, options);
    if (topic !== 'session') return handle;
    const id = (params as { sessionId: string }).sessionId;
    running.set(id, (running.get(id) ?? 0) + 1);
    let closed = false;
    return { ...handle, close() { if (!closed) { closed = true; running.set(id, running.get(id)! - 1); } handle.close(); } };
  }) as typeof f.host.subscribe);
  await fireEvent.press(f.view.getByLabelText(/^Side chats,/)); await sheetOpened();
  await fireEvent.press(f.view.getByRole('button', { name: 'New side chat' })); await act(async () => settleSheets()); await sheetOpened();
  await f.flush();
  await fireEvent.changeText(f.view.getByLabelText('What should it do?'), 'Compare the two flights');
  await fireEvent.press(f.view.getByRole('button', { name: 'Start side chat' })); await f.flush();
  expect(answer).toBeDefined();
  await fireEvent.press(f.view.getByRole('button', { name: 'Close' })); await act(async () => settleSheets()); await f.flush();
  await act(async () => { answer!(); }); await f.flush(); await act(async () => settleSheets()); await f.flush(); await navigationSettled();
  const created = [...running.keys()].filter(id => id !== f.home!.sessionId && id !== f.side.sessionId);
  expect(created.map(id => running.get(id))).toEqual(created.map(() => 0));
  expect(f.view.queryByRole('button', { name: 'Back to Mini' })).not.toBeOnTheScreen();
  await f.view.unmount();
});

test("New routine drafts a request for Mini in the home chat, after what was typed, and sends nothing", async () => {
  const f = await fixture('empty', { watch: true });
  await fireEvent.changeText(f.view.getByTestId('live-composer'), 'Buy milk');
  await settings(f, 'Routines');
  expect(f.view.getByText('No routines yet')).toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('button', { name: 'New routine' })); await navigationSettled(); await f.flush();
  expect(f.view.queryByText('No routines yet')).not.toBeOnTheScreen();
  expect(f.view.getByTestId('live-composer')).toHaveProp('value', `Buy milk\n\n${NEW_ROUTINE_REQUEST}`);
  expect(f.calls!.mock.calls.filter(([method]) => method === 'automations.upsert' || method === 'sessions.send' || method === 'sessions.create')).toEqual([]);
  await f.view.unmount();
});

test('a routine with a schedule the page cannot express shows each condition as text and keeps them through pause and resume from the list and the page', async () => {
  const f = await fixture('empty', { watch: true });
  const agentSet = { worktreeBase: 'main', title: 'Run title', agentMode: 'off', mascot: 'frog', creatorSessionId: 'agent-1' };
  await f.actual('automations.upsert', { automation: { id: 'agent-routine', name: 'Agent routine', prompt: 'Watch the build', harness: 'claude', model: 'claude:opus-5-5', cwd: f.home!.cwd, workspaceMode: 'current', reuseSession: false, scheduleKind: 'daily', time: '07:30', minute: 0, dayOfWeek: 1, missedRunGraceMinutes: 720, targetSessionId: f.home!.sessionId, worktreeBase: 'main', title: 'Run title', agentMode: 'off', mascot: 'frog', creatorSessionId: 'agent-1',
      triggers: [{ id: 'event', kind: 'github', event: 'pull_request.opened', scheduleKind: 'daily', time: '07:30', minute: 0, dayOfWeek: 1, repos: [], repo: '', branch: '', actor: 'anyone' }, { id: 'clock', kind: 'time', event: 'daily', scheduleKind: 'daily', time: '07:30', minute: 0, dayOfWeek: 1, repos: [], repo: '', branch: '', actor: 'anyone' }] } as AutomationUpsert });
  await settings(f, 'Routines');
  expect(f.view.getByText('GitHub pull_request.opened or Daily at 07:30')).toBeOnTheScreen();
  const saved = () => (f.calls!.mock.calls.filter(([method]) => method === 'automations.upsert').at(-1)![1] as { automation: AutomationUpsert }).automation;
  const both = [{ id: 'event', kind: 'github' }, { id: 'clock', kind: 'time' }];
  await fireEvent.press(f.view.getByRole('switch', { name: 'Agent routine on' })); await f.flush();
  expect(saved()).toMatchObject({ enabled: false, triggers: both, ...agentSet });
  expect(saved().triggers).toHaveLength(2);
  await fireEvent.press(f.view.getByRole('switch', { name: 'Agent routine on' })); await f.flush();
  expect(saved()).toMatchObject({ enabled: true, triggers: both });
  await fireEvent.press(f.view.getByRole('button', { name: 'Open Agent routine' })); await navigationSettled(); await f.flush();
  expect(f.view.getByText('GitHub pull_request.opened')).toBeOnTheScreen();
  expect(f.view.getByText('Daily at 07:30')).toBeOnTheScreen();
  expect(f.view.queryByLabelText('Routine name')).toBeNull();
  expect(f.view.queryByRole('button', { name: 'Save' })).toBeNull();
  expect(f.view.queryByRole('button', { name: /Repeats/ })).toBeNull();
  await fireEvent.press(f.view.getByRole('switch', { name: 'Paused' })); await f.flush();
  expect(saved()).toMatchObject({ enabled: false, triggers: both, ...agentSet });
  expect(saved().triggers).toHaveLength(2);
  await f.view.unmount();
});

// Plan task 3.1. Defects: a run reads as the user's bubble, as Mini asking, or shows its raw envelope.
test("a routine's run works in its own run session, so its prompt never reads as the user's message in the home chat", async () => {
  const f = await fixture('empty');
  await f.host.call('automations.upsert', { automation: { ...({ id: 'agent-routine', name: 'Agent routine', prompt: 'Watch the build', harness: 'claude', model: 'claude:opus-5-5', cwd: f.home!.cwd, workspaceMode: 'current', reuseSession: false, scheduleKind: 'daily', time: '07:30', minute: 0, dayOfWeek: 1, missedRunGraceMinutes: 720, targetSessionId: f.home!.sessionId, worktreeBase: 'main', title: 'Run title', agentMode: 'off', mascot: 'frog', creatorSessionId: 'agent-1',
      triggers: [{ id: 'event', kind: 'github', event: 'pull_request.opened', scheduleKind: 'daily', time: '07:30', minute: 0, dayOfWeek: 1, repos: [], repo: '', branch: '', actor: 'anyone' }, { id: 'clock', kind: 'time', event: 'daily', scheduleKind: 'daily', time: '07:30', minute: 0, dayOfWeek: 1, repos: [], repo: '', branch: '', actor: 'anyone' }] }), name: 'Morning brief', prompt: 'Summarize my day' } as AutomationUpsert });
  await f.host.call('automations.runNow', { id: 'agent-routine' }, { commandId: 'run' }); await f.flush(); await f.flush();
  expect(f.view.queryByText('Summarize my day')).not.toBeOnTheScreen();
  expect(f.view.queryByText('Mini asked')).not.toBeOnTheScreen();
  expect(f.view.queryByText(/<minicode/)).not.toBeOnTheScreen();
  await f.view.unmount();
});

// Defect: while ensure makes a deleted home again, the onboarded user is sent back to first-run setup and its refusal reads as setup.
test('an onboarded phone whose home is being made again shows the refusal and Retry, not setup', async () => {
  const f = await fixture('empty', { onboarded: false, homeless: true, refuseEnsure: 'Could not make the home: no usable agent CLI' });
  expect(f.view.getByText('Could not make the home: no usable agent CLI')).toBeOnTheScreen();
  expect(f.view.queryByText(/^Set up/)).toBeNull();
  await fireEvent.press(f.view.getByRole('button', { name: 'Retry' })); await f.flush(); await f.flush();
  expect(f.calls!.mock.calls.filter(([method]) => method === 'minibot.home.ensure')).toHaveLength(2);
  expect(f.view.getByLabelText('Message Nova')).toBeOnTheScreen();
  await f.view.unmount();
});
// Defects (R2): the home header names the agent instead of what its session does, a running turn or
// an approval doesn't show, background commands after a settled turn read as Working, or a side
// page's header keeps saying Conversation.
test('the home header shows the bot and its run status, and a side page its own', async () => {
  const f = await fixture('agents');
  const header = () => f.view.getByRole('button', { name: 'Settings' });
  expect(header()).toHaveTextContent('MiniIdle');
  await fireEvent.changeText(f.view.getByLabelText('Message Mini'), 'Start working');
  await fireEvent.press(f.view.getByRole('button', { name: 'Send' })); await f.flush();
  expect(header()).toHaveTextContent('MiniThinking…');
  // The mock turn's steps land 120 ms apart; its third opens an approval.
  await act(async () => f.scheduler.advance(1000)); await f.flush();
  expect(header()).toHaveTextContent('MiniWaiting for approval…');
  expect(f.view.queryByText(/Claude Code ·/)).not.toBeOnTheScreen();
  await openSide(f, 'Run the auth tests');
  expect(f.view.getByRole('button', { name: 'Run the auth tests, Background command · pnpm dev…' })).toBeOnTheScreen();
  await f.view.unmount();
});

test('a side chat announces its title and changing run status as the actions button name', async () => {
  const f = await fixture();
  await openSide(f, 'Real conversation');
  expect(f.view.getByRole('button', { name: 'Real conversation, Idle' })).toHaveProp('accessibilityHint', 'Opens conversation actions');
  await fireEvent.changeText(f.view.getByLabelText('Message'), 'Start working');
  await fireEvent.press(f.view.getByRole('button', { name: 'Send' })); await f.flush();
  expect(f.view.getByRole('button', { name: 'Real conversation, Thinking…' })).toBeEnabled();
  await act(async () => f.scheduler.advance(1000)); await f.flush();
  const actions = f.view.getByRole('button', { name: 'Real conversation, Waiting for approval…' });
  await fireEvent.press(actions); await sheetOpened();
  expect(f.view.getByRole('button', { name: 'Archive' })).toBeOnTheScreen();
  await f.view.unmount();
});

test('an unavailable side chat announces its placeholder title and disabled actions state', async () => {
  const runtime = await createSyntheticRuntime('conversation-loading');
  const view = await render(<LiveApp runtime={runtime} previewPath="session/minibot-synthetic/agent-parent" />);
  const actions = view.getByRole('button', { name: 'Conversation' });
  expect(actions).toHaveProp('accessibilityState', { disabled: true });
  expect(actions).toBeDisabled();
  expect(actions.props.accessibilityHint).toBeUndefined();
  await view.unmount(); runtime.dispose();
});

// Owner, 2026-10-30: the load shows one centered animation and no composer. Defects: a skeleton or composer shows while history loads.
test('a conversation loading its history shows only the centered loading state', async () => {
  const runtime = await createSyntheticRuntime('conversation-loading');
  const view = await render(<LiveApp runtime={runtime} previewPath="session/minibot-synthetic/agent-parent" />);
  expect(view.getByText('Loading conversation')).toBeOnTheScreen();
  expect(view.queryByPlaceholderText(/Message/)).toBeNull();
  expect(view.queryByText(/Say hi/)).toBeNull();
  await view.unmount(); runtime.dispose();
});

// Owner, 2026-10-30: opening never shows the feed scrolling down. Defects: the list mounts from its oldest turn, or shows before it is placed.
test('a long feed mounts its newest turns, hidden until the list reports it reached the bottom', async () => {
  jest.useFakeTimers();
  const runtime = await createSyntheticRuntime('long-feed');
  const view = await render(<LiveApp runtime={runtime} previewPath="session/minibot-synthetic/agent-parent" />);
  await act(async () => { jest.advanceTimersByTime(0); });
  const list = await view.findByTestId('live-transcript');
  expect(list).toHaveStyle({ opacity: 0 });
  expect(view.getByTestId('side-chat-header')).toBeVisible();
  expect(view.getByTestId('composer-dock')).toBeVisible();
  expect(view.getByText('Synthetic question 120')).toBeOnTheScreen();
  expect(view.queryByText('Synthetic question 1')).toBeNull();
  await fireEvent(list, 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 400, height: 900 } } });
  await fireEvent(list, 'contentSizeChange', 400, 5000);
  expect(view.getByTestId('live-transcript')).toHaveStyle({ opacity: 0 });
  await fireEvent.scroll(list, { nativeEvent: { contentOffset: { x: 0, y: 4100 }, layoutMeasurement: { width: 400, height: 900 }, contentSize: { width: 400, height: 5000 } } });
  expect(view.getByTestId('live-transcript')).toHaveStyle({ opacity: 1 });
  await view.unmount(); runtime.dispose();
  jest.useRealTimers();
});

// Round 5: side headers must overlay rather than shorten the feed; bot text uses the whole measure.
test('side chat header floats over the full-height feed and replies have no bubble', async () => {
  const f = await fixture('agents');
  await openSide(f, 'Run the auth tests');
  expect(f.view.getByTestId('side-chat-header')).toHaveStyle({ position: 'absolute', left: 10, right: 10 });
  const transcript = f.view.getByTestId('live-transcript');
  expect(transcript.props.contentContainerStyle.paddingTop).toBeGreaterThanOrEqual(114);
  expect(transcript.props.automaticallyAdjustKeyboardInsets).toBe(true);
  let reply = f.view.getByText("The auth tests run in the background; I'll pick them up when they finish.").parent!;
  while (StyleSheet.flatten(reply.props.style)?.alignSelf === undefined) reply = reply.parent!;
  const style = StyleSheet.flatten(reply.props.style);
  expect(style).toMatchObject({ alignSelf: 'stretch' });
  expect(style.backgroundColor).toBeUndefined();
  expect(style.paddingHorizontal).toBeUndefined();
  expect(style.borderRadius).toBeUndefined();
  await f.view.unmount();
});

test('the home preview opens the floating chat without onboarding and keeps the last message clear of the dock', async () => {
  const runtime = await createSyntheticRuntime('home');
  const view = await render(<LiveApp runtime={runtime} />);
  await waitFor(() => expect(view.getByRole('button', { name: 'Settings' })).toHaveTextContent('MiniIdle'));
  expect(view.getByTestId('home-chat-header')).toHaveStyle({ position: 'absolute', top: 0, left: 0, right: 0 });
  expect(view.getByLabelText('Message Mini')).toBeOnTheScreen();
  const transcript = view.getByTestId('live-transcript'), dock = view.getByTestId('composer-dock');
  await fireEvent(dock, 'layout', { nativeEvent: { layout: { height: 142, width: 370 } } });
  expect(view.getByTestId('live-transcript').props.contentContainerStyle.paddingBottom).toBeGreaterThan(142 + 28);
  await fireEvent(transcript, 'scrollBeginDrag', { nativeEvent: {} });
  await fireEvent.scroll(transcript, { nativeEvent: { contentOffset: { y: 100 }, layoutMeasurement: { height: 800 }, contentSize: { height: 2200 } } });
  expect(view.getByLabelText('Jump to latest')).toBeOnTheScreen();
  // The composer keeps its size and controls away from the thread's end (owner, 2026-10-30).
  expect(StyleSheet.flatten(dock.props.style)?.transform).toBeUndefined();
  expect(view.getByRole('button', { name: 'Attach' })).toBeOnTheScreen();
  await fireEvent.press(view.getByLabelText('Jump to latest'));
  expect(view.queryByLabelText('Jump to latest')).not.toBeOnTheScreen();
  await view.unmount(); runtime.dispose();
});

// Composer mock 10 · Grows on the phone. Defects: the chip names another model, a pick on another harness goes through
// unasked, or the configure targets another session or drops the home's access; the sheet squeezes or stretches the
// harness bar (owner, 2026-10-30 screenshots).
test('the composer chip opens the model sheet and asks before moving Mini to another harness', async () => {
  jest.useFakeTimers();
  const f = await fixture();
  const calls = jest.spyOn(f.host, 'call');
  await f.flush(); await f.flush();
  await fireEvent.press(f.view.getByRole('button', { name: 'Model: Claude Opus 5.5' })); await sheetOpened(); await f.flush();
  expect(f.view.getByRole('radio', { name: 'Claude Opus 5.5' })).toBeChecked();
  // A ScrollView isn't an accessible element, so role queries skip it; the bar is the tab's nearest tablist.
  let bar = f.view.getByRole('tab', { name: 'Claude Code' }).parent;
  while (bar && bar.props.accessibilityRole !== 'tablist') bar = bar.parent;
  expect(bar).toHaveStyle({ flexGrow: 0, flexShrink: 0 });
  // Owner, 2026-10-30: the tabs run off the sheet's edge from a first tab on the body's margin, as Minicode's do.
  expect(bar!.props.style).not.toHaveProperty('marginHorizontal');
  expect(bar!.props.contentContainerStyle).toMatchObject({ paddingHorizontal: 16 });
  await fireEvent.press(f.view.getByRole('tab', { name: 'Codex' }));
  await fireEvent.press(f.view.getByRole('radio', { name: 'GPT-5.4' })); await act(async () => jest.advanceTimersByTime(250)); await act(async () => settleSheets()); await f.flush();
  expect(f.view.getByText('Switch Mini to Codex?')).toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('button', { name: 'Switch' })); await act(async () => jest.advanceTimersByTime(250)); await f.flush();
  expect(calls.mock.calls.filter(([method]) => method === 'sessions.configure').map(([, params]) => params)).toEqual([expect.objectContaining({ sessionId: f.created.sessionId, harness: 'codex', model: 'codex:gpt-5.4' })]);
  expect(f.view.getByRole('button', { name: 'Model: GPT-5.4' })).toBeOnTheScreen();
  await f.view.unmount(); jest.useRealTimers();
});

// Owner, 2026-10-30. Defects: a picker stays in the input row, the row grows the composer's one-row rule into two, or an effort pick changes the model.
test('the model and effort pickers sit under the composer, which keeps one row until there is a draft', async () => {
  jest.useFakeTimers();
  const f = await fixture();
  const calls = jest.spyOn(f.host, 'call');
  await f.flush(); await f.flush();
  const input = f.view.getByTestId('live-composer'), field = f.view.getByTestId('composer-input').parent!;
  expect(within(field).getByRole('button', { name: 'Attach' })).toBeOnTheScreen();
  expect(within(field).queryByRole('button', { name: /^Model: / })).toBeNull();
  expect(within(field).queryByRole('button', { name: /^Effort: / })).toBeNull();
  await fireEvent.changeText(input, 'A draft');
  expect(f.view.getByTestId('composer-input')).toHaveStyle({ marginBottom: 46 });
  expect(f.view.getByRole('button', { name: 'Model: Claude Opus 5.5' })).toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('button', { name: 'Effort: High' })); await sheetOpened(); await f.flush();
  await fireEvent.press(f.view.getByRole('radio', { name: 'Low' })); await act(async () => jest.advanceTimersByTime(250)); await act(async () => settleSheets()); await f.flush();
  expect(calls.mock.calls.filter(([method]) => method === 'sessions.configure').map(([, params]) => params)).toEqual([expect.objectContaining({ sessionId: f.created.sessionId, harness: 'claude', model: 'claude:opus-5-5', modelSettings: { effort: 'low' } })]);
  expect(f.view.getByRole('button', { name: 'Effort: Low' })).toBeOnTheScreen();
  await f.view.unmount(); jest.useRealTimers();
});
// Defect: Show model picker off leaves the row's space, or changes the session's agent.
test('Show model picker off hides the row and configures nothing', async () => {
  jest.useFakeTimers();
  const f = await fixture('empty', { modelPicker: { shown: () => false, set() {}, subscribe: () => () => {} } });
  const calls = jest.spyOn(f.host, 'call');
  await f.flush(); await f.flush();
  expect(f.view.queryByRole('button', { name: /^Model: / })).toBeNull();
  expect(f.view.queryByRole('button', { name: /^Effort: / })).toBeNull();
  expect(f.view.getByTestId('live-composer')).toBeOnTheScreen();
  expect(calls.mock.calls.filter(([method]) => method === 'sessions.configure')).toEqual([]);
  await f.view.unmount(); jest.useRealTimers();
});

// Defects: a file shows without its kind and size, or a sent message drops its files.
test('an attached PDF shows its kind and size in the composer and in the sent message', async () => {
  const f = await fixture();
  jest.mocked(File).mockImplementation(() => ({ size: 3, open: () => ({ offset: 0, readBytes: () => new Uint8Array([1, 2, 3]), close() {} }) }) as unknown as File);
  jest.mocked(DocumentPicker.getDocumentAsync).mockResolvedValueOnce({ canceled: false, assets: [{ uri: 'file:///synthetic/Lisbon.pdf', name: 'Lisbon.pdf', mimeType: 'application/pdf', size: 3 }] } as never);
  await attach(f, 'Files');
  expect(f.view.getByLabelText('Lisbon.pdf, PDF · 3 B')).toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('button', { name: 'Send' })); await f.flush();
  expect(f.view.queryByRole('button', { name: 'Remove Lisbon.pdf' })).toBeNull();
  expect(f.view.getByLabelText('Lisbon.pdf, PDF · 3 B')).toBeOnTheScreen();
  await f.view.unmount();
});
test('the home header rests at Idle once its finished turn was read on screen (defect: the Mini pill says Done or Stopped forever)', async () => {
  jest.useFakeTimers();
  const f = await fixture('empty', { history: true });
  await act(async () => jest.advanceTimersByTime(1000)); await f.flush();
  const row = (await f.host.call('sessions.list', { projectId: f.home!.projectId })).find(item => item.id === f.home!.sessionId)!;
  expect(row.latestTurn?.state).toBe('stopped');
  expect(row.seenAt ?? 0).toBeGreaterThanOrEqual(row.updatedAt);
  await act(async () => jest.advanceTimersByTime(DONE_HELD_MS)); await f.flush();
  const header = within(f.view.getByTestId('home-chat-header'));
  expect(header.getByText('Idle')).toBeOnTheScreen();
  expect(header.queryByText(/^(Done|Stopped by you)$/)).toBeNull();
  await f.view.unmount();
});
