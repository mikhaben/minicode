import 'expo';
import '../app/runtime';
import { AppState } from 'react-native';
import { act, fireEvent, screen, within } from '@testing-library/react-native';
import { HostError } from '@minicode/host';
import type { Attachment } from '@minicode/protocol';
import { disposeMachineData } from '../data/sourceData';
import { machineCaches } from '../data/clientRuntime';
import { ClientCommands, draftKey } from '../data/commands';
import { DEMO } from '../testing/chat';
import { loadPrefsSync, updatePrefs } from '../data/prefs';
import { launchChat } from '../testing/chatWorld';
import { presentSheets, settle } from '../testing/home';

const sessionId = 'session-3';
const text = 'An unsent host draft';
const attachments: Attachment[] = [{ blobId: '00000000-0000-4000-8000-000000000001', kind: 'image', mimeType: 'image/png', name: 'sidebar.png', size: 68 }];
const mockedCurrentState = Object.getOwnPropertyDescriptor(AppState, 'currentState')!;
beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); updatePrefs({ undoSend: false }); Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true, writable: true }); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); Object.defineProperty(AppState, 'currentState', mockedCurrentState); });

async function draft() {
  const world = await launchChat();
  await world.source.call('sessions.draft', { sessionId, text, attachments }, { commandId: 'host-draft' });
  await world.openChat(sessionId);
  return world;
}

test('a host draft is labelled, sends its block and attachments, and preserves the composer draft', async () => {
  const world = await draft();
  expect(screen.getByText('Draft')).toBeOnTheScreen();
  await fireEvent.changeText(screen.getByLabelText('Message'), text);
  await fireEvent.press(screen.getByRole('button', { name: 'Send draft' }));
  await settle(world.scheduler);
  // The draft's files come back as the mock daemon stored them, stamped with the drafting connection's kind (backend D359).
  expect(world.called('sessions.send').map(call => call.params)).toEqual([{ sessionId, text, attachments: attachments.map(file => ({ ...file, origin: { kind: 'desktop' } })), draftBlockId: 'host-draft', followUp: 'steer' }]);
  expect(screen.queryByText('Draft')).not.toBeOnTheScreen();
  expect(screen.getByLabelText('Message')).toHaveDisplayValue(text);
});

test('Remove draft removes that block; both draft actions are disabled offline', async () => {
  const world = await draft();
  expect(screen.getByRole('button', { name: 'Send draft' })).toBeEnabled();
  await fireEvent.press(screen.getByRole('button', { name: 'Remove draft' }));
  await settle(world.scheduler);
  expect(world.called('sessions.removeDraft').map(call => call.params)).toEqual([{ sessionId, draftBlockId: 'host-draft' }]);
  expect(screen.queryByText(text)).not.toBeOnTheScreen();
  await act(async () => { await world.source.call('sessions.draft', { sessionId, text }, { commandId: 'host-draft-offline' }); });
  await settle(world.scheduler);
  await act(async () => world.offline());
  expect(screen.getByRole('button', { name: 'Send draft' })).toBeDisabled();
  expect(screen.getByRole('button', { name: 'Remove draft' })).toBeDisabled();
});

test('a lost draft-removal receipt stays retryable after its block disappears', async () => {
  const world = await draft();
  let fail = true;
  const original = world.source.call.bind(world.source);
  world.source.call = (async (method, params, options) => {
    const result = await original(method, params, options);
    if (method === 'sessions.removeDraft' && fail) { fail = false; throw new HostError('Lost draft removal', { uncertain: true }); }
    return result;
  }) as typeof original;
  await fireEvent.press(screen.getByRole('button', { name: 'Remove draft' }));
  await settle(world.scheduler);
  expect(screen.queryByText(text)).not.toBeOnTheScreen();
  expect(screen.getByText(/Draft removal delivery not confirmed/)).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Retry original command' }));
  await settle(world.scheduler);
  expect(world.called('sessions.removeDraft')).toHaveLength(2);
  expect(screen.queryByText(/Draft removal delivery not confirmed/)).not.toBeOnTheScreen();
});

// Review F4#3. Defect: a draft removal refused because the draft was already gone stays in the
// chat for the rest of the run.
test('a refused draft removal leaves once its draft is gone', async () => {
  const world = await draft();
  const original = world.source.call.bind(world.source);
  world.source.call = (async (method, params, options) => {
    const result = await original(method, params, options);
    if (method === 'sessions.removeDraft') throw new HostError('Draft already removed');
    return result;
  }) as typeof original;
  await fireEvent.press(screen.getByRole('button', { name: 'Remove draft' }));
  await settle(world.scheduler);
  expect(screen.queryByText(text)).not.toBeOnTheScreen();
  expect(screen.queryByText('Draft already removed')).not.toBeOnTheScreen();
});

test('an inherited draft does not replace the last sent turn eligible for Edit', async () => {
  const world = await launchChat();
  const { sessionId } = await world.source.call('sessions.create', { projectId: 'project-minicode', harness: 'pi', model: 'pi:default', runtimeMode: 'supervised', initialMessage: { text: 'Original prompt' } });
  const row = (await world.source.call('sessions.list', { projectId: 'project-minicode' })).find(item => item.id === sessionId)!;
  await world.source.call('sessions.cancel', { sessionId, runId: row.runId! });
  await world.source.call('sessions.draft', { sessionId, text }, { commandId: 'host-draft' });
  await world.openChat(sessionId);
  await fireEvent(within(screen.getByTestId(/^turn:user:(?!host-draft)/)).getByText('Original prompt'), 'longPress');
  await presentSheets(); await settle(world.scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Edit and resend' }));
  await presentSheets();
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('Original prompt');
});

async function restart() {
  await screen.unmount();
  machineCaches.flush();
  disposeMachineData();
  return launchChat();
}
const savedDrafts = () => { machineCaches.flush(); machineCaches.dropMemory(); return machineCaches.drafts.read(); };

test("composer text typed before a restart is back after it, and the accepted send clears it on disk", async () => {
  const first = await launchChat();
  await first.openChat(sessionId);
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Words I had not sent');
  const second = await restart();
  await second.openChat(sessionId);
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('Words I had not sent');
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(second.scheduler);
  expect(second.called('sessions.send').map(call => (call.params as { text: string }).text)).toEqual(['Words I had not sent']);
  expect(savedDrafts()[draftKey(DEMO, { sessionId })]).toBeUndefined();
});

test('a restored draft that names an MCP server and an automation still sends both', async () => {
  const server = { provider: 'claude', name: 'github', scope: 'user', configPath: '/synthetic/.claude.json' };
  machineCaches.drafts.write(draftKey(DEMO, { sessionId }), { text: 'Ask @github and @@Nightly report', mcpTags: [{ token: '@github', server }], automations: [{ id: 'automation-1', name: 'Nightly report' }] });
  machineCaches.flush(); machineCaches.dropMemory();
  const world = await launchChat();
  await world.openChat(sessionId);
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(world.scheduler);
  const [sent] = world.called('sessions.send').map(call => (call.params as { text: string }).text);
  expect(sent).toContain('Use the configured server "github" (claude)');
  expect(sent).toContain('[@@Nightly report](automation:automation-1)');
});

test('only text, MCP tags and automations are saved: attachments, note cards, objectives and new-session settings stay in memory', () => {
  const written: unknown[] = [];
  const cache = { read: () => ({}), write: (_key: string, draft: unknown) => { written.push(draft); }, forget() {} };
  const client = new ClientCommands(undefined, cache);
  const key = draftKey(DEMO, { projectId: 'project-minicode' });
  client.edit(key, 'A new session');
  client.addUpload(key, { id: 'upload', name: 'picked.png', mimeType: 'image/png', size: 1, state: 'uploading', progress: 0, uri: 'file:///picked.png' } as never, () => {});
  client.setNoteCard(key, { noteId: 'note', title: 'Note' } as never);
  client.setObjectives(key, ['Ship it']);
  client.setComposerState(key, { editing: true, config: { harness: 'claude', model: 'claude:opus-5-5', modelSettings: {}, runtimeMode: 'supervised' } });
  expect(written).toEqual([{ text: 'A new session' }]);
  client.edit(key, '');
  expect(written.at(-1)).toBeUndefined();
  client.dispose();
});

test("disconnecting a machine deletes its saved drafts and keeps another machine's", async () => {
  machineCaches.drafts.write(draftKey(DEMO, { sessionId }), { text: 'On the demo machine' });
  machineCaches.drafts.write(draftKey('other-machine', { sessionId }), { text: 'On another machine' });
  machineCaches.flush();
  disposeMachineData(DEMO);
  expect(Object.keys(savedDrafts())).toEqual([draftKey('other-machine', { sessionId })]);
});
