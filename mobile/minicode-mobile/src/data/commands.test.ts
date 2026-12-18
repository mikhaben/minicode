import 'expo';
import '../app/runtime';
import { createElement } from 'react';
import { act, fireEvent, render, screen } from '@testing-library/react-native';
import { HostError, type HostDataSource, type HostStatus } from '@minicode/host';
import { RECEIPT_WINDOW_MS, type QueuedSend } from '@minicode/client';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { HostSession, SessionCreateParams } from '@minicode/protocol';
import { ChatHarness, DEMO, openSession } from '../testing/chat';
import { readTranscript, saveTranscript } from './transcriptCache';
import { serveDemo, serveMachines } from '../testing/machines';
import { disposeSessionStore } from './sessionStore';
import { loadPrefsSync, updatePrefs } from './prefs';
import { ClientCommands, draftKey, operationKey, retryKey, type UploadItem } from './commands';
import { machineCaches, nativeClient } from './clientRuntime';
import { useClientCommands } from '../app/ClientContext';
import { Composer } from '../chat/Composer';
import { disposeMachineData } from './sourceData';
import { launchChat, type ChatWorld } from '../testing/chatWorld';
import { fakeFileSystem } from '../testing/fakeFileSystem';
import { settle } from '../testing/home';
import { navigationRef } from '../app/AppNavigator';
import { swipeBack } from '../testing/navigation';
import type { MachineKey } from './machines';
import { DisconnectConfirmSheet } from '../sheets/ConfirmSheet';

const create: SessionCreateParams = { projectId: 'project-minicode', harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised' };
const machineKey: MachineKey = DEMO;
const at = { machine: machineKey };
const configureHost = (source: HostDataSource) => serveMachines({ [machineKey]: source });
const draft = (sessionId: string) => draftKey(machineKey, { sessionId });
// The store notifies on animation frames; fake timers keep them inside each test.
beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); updatePrefs({ undoSend: false }); });
afterEach(() => { disposeSessionStore(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });
test('acknowledgment loss retries the immutable ID/params once and preserves a newer draft', async () => {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  scheduler.advance(0);
  const receipt = await source.call('sessions.create', create, { commandId: 'create-test' });
  const requests: { commandId?: string; text: string }[] = [];
  let lost = false;
  const decorated: HostDataSource = { ...source, call: async (method, params, options) => {
    const result = await source.call(method, params, options);
    if (method === 'sessions.send' && 'text' in params && typeof params.text === 'string') {
      requests.push({ commandId: options?.commandId, text: params.text });
      if (!lost) { lost = true; throw new HostError('Acknowledgment lost', { kind: 'disconnected', uncertain: true }); }
    }
    return result;
  } };
  configureHost(decorated);
  const client = new ClientCommands();
  const id = receipt.sessionId;
  client.edit(draft(id), 'Original');
  const params = { sessionId: id, text: 'Original' };
  await client.execute(`send:${id}`, 'sessions.send', params, at);
  expect(client.getSnapshot().operations.get(`send:${id}`)?.kind).toBe('uncertain');
  client.edit(draft(id), 'Newer draft'); params.text = 'Changed caller params';
  await client.retry(`send:${id}`);
  expect(requests).toHaveLength(2);
  expect(requests[0].commandId).toBeDefined();
  expect(requests[1]).toEqual(requests[0]);
  expect(requests[1].text).toBe('Original');
  expect(client.getSnapshot().drafts.get(draft(id))?.text).toBe('Newer draft');
  const session = openSession(id); scheduler.advance(0);
  expect(session.value()?.session.blocks?.filter(block => block.role === 'user')).toHaveLength(1);
  session.release();
});

test('pending duplicate sends have one effect; receipts clear only the submitted revision/session', async () => {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  const receipt = await source.call('sessions.create', create);
  let release!: () => void;
  const held = new Promise<void>(resolve => { release = resolve; });
  configureHost({ ...source, call: async (method, params, options) => {
    const result = await source.call(method, params, options);
    if (method === 'sessions.send') await held;
    return result;
  } });
  const client = new ClientCommands(), id = receipt.sessionId;
  client.edit(draft(id), 'First');
  const sending = client.execute(`send:${id}`, 'sessions.send', { sessionId: id, text: 'First' }, at);
  expect(await client.execute(`send:${id}`, 'sessions.send', { sessionId: id, text: 'Duplicate' }, at)).toBeUndefined();
  client.edit(draft(id), 'Edited before receipt'); client.edit(draft('other-session'), 'Other draft');
  release(); await sending;
  expect(client.getSnapshot().drafts.get(draft(id))?.text).toBe('Edited before receipt');
  expect(client.getSnapshot().drafts.get(draft('other-session'))?.text).toBe('Other draft');
  const session = openSession(id); scheduler.advance(0);
  expect(session.value()?.session.blocks?.filter(block => block.role === 'user')).toHaveLength(1);
  session.release();
});

test('accepted sends clear unchanged drafts; real busy refusals preserve text', async () => {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler }); configureHost(source);
  const receipt = await source.call('sessions.create', create);
  const client = new ClientCommands(), id = receipt.sessionId;
  client.edit(draft(id), 'First'); await client.execute(`send:${id}`, 'sessions.send', { sessionId: id, text: 'First' }, at);
  expect(client.getSnapshot().drafts.get(draft(id))?.text).toBe('');
  client.edit(draft(id), 'Second'); await client.execute(`send:${id}`, 'sessions.send', { sessionId: id, text: 'Second' }, at);
  expect(client.getSnapshot().operations.get(`send:${id}`)).toMatchObject({ kind: 'refused', message: 'Stop the running turn first' });
  expect(client.getSnapshot().drafts.get(draft(id))?.text).toBe('Second');
});

test('a stale rendered send cannot clear a newer draft even before the component catches up', async () => {
  const source = createMockHost({ scenario: 'demo', scheduler: createManualScheduler() }); configureHost(source);
  const receipt = await source.call('sessions.create', create);
  const client = new ClientCommands();
  client.edit(draft(receipt.sessionId), 'New draft');
  await client.execute(`send:${receipt.sessionId}`, 'sessions.send', { sessionId: receipt.sessionId, text: 'Older rendered text' }, at);
  expect(client.getSnapshot().drafts.get(draft(receipt.sessionId))?.text).toBe('New draft');
});

test('the daemon prompt limit is visible and leaves the unsupported draft intact', async () => {
  const source = createMockHost({ scenario: 'demo', scheduler: createManualScheduler() }); configureHost(source);
  const receipt = await source.call('sessions.create', create);
  const client = new ClientCommands();
  const text = 'x'.repeat(256001);
  client.edit(draft(receipt.sessionId), text);
  await client.execute(`send:${receipt.sessionId}`, 'sessions.send', { sessionId: receipt.sessionId, text }, at);
  expect(client.getSnapshot().operations.get(`send:${receipt.sessionId}`)).toMatchObject({ kind: 'refused', message: 'prompt_chars=256000, asked for 256001' });
  expect(client.getSnapshot().drafts.get(draft(receipt.sessionId))?.text).toBe(text);
});

const upload = (id: string): UploadItem => ({ id, name: `${id}.png`, mimeType: 'image/png', size: 10, kind: 'image', state: 'uploading', progress: 0, uri: `file:///fake/${id}.png` });

// A retry must reach the machine that saw the first attempt. Defects: the send drops `env`, or the
// retry goes to another machine or twice.
test("a send carries its machine's env, and its retry hits that env once", async () => {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  scheduler.advance(0);
  const remote = 'mock-remote';
  const [project] = await source.call('projects.list', {}, { env: remote });
  const receipt = await source.call('sessions.create', { ...create, projectId: project!.id }, { env: remote });
  const sends: { env?: string; commandId?: string }[] = [];
  let lost = false;
  const decorated: HostDataSource = { ...source, call: async (method, params, options) => {
    if (method === 'sessions.send') sends.push({ env: options?.env, commandId: options?.commandId });
    const result = await source.call(method, params, options);
    if (method === 'sessions.send' && !lost) { lost = true; throw new HostError('Acknowledgment lost', { kind: 'disconnected', uncertain: true }); }
    return result;
  } };
  serveMachines({ [machineKey]: decorated, [remote]: decorated });
  const key = operationKey(remote, `send:${receipt.sessionId}`);
  const client = new ClientCommands();
  await client.execute(key, 'sessions.send', { sessionId: receipt.sessionId, text: 'On the gateway' }, { machine: remote });
  expect(sends).toEqual([{ env: remote, commandId: expect.any(String) }]);
  expect(client.getSnapshot().operations.get(key)?.kind).toBe('uncertain');
  expect((await client.retry(key))?.kind).toBe('accepted');
  expect(sends[1]).toEqual(sends[0]);
  expect(sends).toHaveLength(2);
  let session: HostSession | undefined;
  const subscription = source.subscribe('session', { sessionId: receipt.sessionId }, { snapshot(sync) { if (sync.kind === 'snapshot') session = sync.value; }, event() {} }, { env: remote });
  scheduler.advance(0);
  expect(session?.session.blocks?.filter(block => block.role === 'user')).toHaveLength(1);
  subscription.close();
});

// D65: attachments and the note card are part of the draft, so a change to either after sending
// survives the late receipt. Defect: the receipt compares only text and clears the newer tiles.
test('a late receipt clears only the accepted draft revision, attachments and note card included', async () => {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  const receipt = await source.call('sessions.create', create);
  let release!: () => void;
  const held = new Promise<void>(resolve => { release = resolve; });
  configureHost({ ...source, call: async (method, params, options) => {
    const result = await source.call(method, params, options);
    if (method === 'sessions.send') await held;
    return result;
  } });
  const client = new ClientCommands(), id = receipt.sessionId;
  client.edit(draft(id), 'Look at this');
  const sending = client.execute(`send:${id}`, 'sessions.send', { sessionId: id, text: 'Look at this' }, at);
  client.addUpload(draft(id), upload('late-tile'), () => {});
  client.setNoteCard(draft(id), { id: 'note-1', slug: 'note-1', title: 'Plan', body: 'Steps' });
  release(); await sending;
  expect(client.getSnapshot().drafts.get(draft(id))).toMatchObject({ text: 'Look at this', attachments: [{ id: 'late-tile' }], noteCard: { id: 'note-1' } });
});

// A photo or a note with no text is still unsent work, and it belongs to its machine. Defect: only
// text counts as a draft, or Disconnect asks about another machine's drafts.
test("a machine's work counts attachment-only and note-only drafts, and only its own", () => {
  const client = new ClientCommands();
  expect(client.machineWork(machineKey).drafts).toBe(0);
  client.addUpload(draft('session-a'), upload('photo'), () => {});
  expect(client.machineWork(machineKey).drafts).toBe(1);
  client.setNoteCard(draftKey(machineKey, { projectId: 'project-minicode' }), { id: 'note-1', slug: 'note-1', title: 'Plan', body: 'Steps' });
  expect(client.machineWork(machineKey).drafts).toBe(2);
  client.setObjectives(draftKey(machineKey, { projectId: 'objectives-only' }), ['Keep context']);
  expect(client.machineWork(machineKey).drafts).toBe(3);
  expect(client.machineWork('another-machine').drafts).toBe(0);
});

// Owner 2026-10-14 ("Replace, ask on drafts"). Defects: a reset machine's drafts survive its
// replacement, their uploads keep running, or another machine's drafts go with them.
test("forgetting a reset machine deletes only its drafts and aborts their uploads", () => {
  const client = new ClientCommands();
  const abort = jest.fn();
  client.addUpload(draft('session-a'), upload('photo'), abort);
  client.edit(draftKey('another-machine', { sessionId: 'session-a' }), 'kept');
  client.forgetMachine(machineKey);
  expect(client.machineWork(machineKey)).toEqual({ drafts: 0, pending: 0, uncertain: 0, queued: 0 });
  expect(abort).toHaveBeenCalledTimes(1);
  expect(client.getSnapshot().drafts.get(draftKey('another-machine', { sessionId: 'session-a' }))?.text).toBe('kept');
});

test("a disconnected machine's drafts leave memory with their disk copy, so a reconnect starts empty and the same text typed again is saved", () => {
  const client = new ClientCommands(undefined, machineCaches.drafts);
  client.edit(draft('session-a'), 'typed before the disconnect');
  client.edit(draftKey('another-machine', { sessionId: 'session-a' }), 'kept');
  machineCaches.flush();
  disposeMachineData(machineKey);
  expect(client.getSnapshot().drafts.has(draft('session-a'))).toBe(false);
  expect(client.getSnapshot().drafts.get(draftKey('another-machine', { sessionId: 'session-a' }))?.text).toBe('kept');
  client.edit(draft('session-a'), 'typed before the disconnect');
  machineCaches.flush(); machineCaches.dropMemory();
  expect(machineCaches.drafts.read()[draft('session-a')]?.text).toBe('typed before the disconnect');
  client.dispose();
});

test('the disconnect confirmation says the drafts and queued messages will be deleted and the unconfirmed commands stay', async () => {
  await render(createElement(DisconnectConfirmSheet, { name: 'atlas', work: { drafts: 2, pending: 1, uncertain: 0, queued: 1 }, data: undefined, resolve() {} }));
  expect(screen.getByText('This iPhone’s pairing with atlas ends. To connect again, you need a new pairing code from atlas. Your 2 drafts and 1 queued message will be deleted. Your 1 unconfirmed command stays here for when you connect again.')).toBeOnTheScreen();
});

// Session ids are daemon-local: the mock reuses them in every world. Defects: drafts or operation
// state keyed by session id alone, or a disposed source's late receipt still publishing.
test('two machines with the same session id keep separate drafts; a disposed source drops late results', async () => {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  const receipt = await source.call('sessions.create', create);
  let release!: () => void;
  const held = new Promise<void>(resolve => { release = resolve; });
  configureHost({ ...source, call: async (method, params, options) => {
    const result = await source.call(method, params, options);
    if (method === 'sessions.send') await held;
    return result;
  } });
  const other: MachineKey = 'remote-env', id = receipt.sessionId;
  const client = new ClientCommands();
  client.edit(draft(id), 'For the demo');
  client.edit(draftKey(other, { sessionId: id }), 'For the remote');
  const sending = client.execute(operationKey(machineKey, `send:${id}`), 'sessions.send', { sessionId: id, text: 'For the demo' }, at);
  expect(client.getSnapshot().operations.get(operationKey(other, `send:${id}`))).toBeUndefined();
  release(); await sending;
  expect(client.getSnapshot().drafts.get(draft(id))?.text).toBe('');
  expect(client.getSnapshot().drafts.get(draftKey(other, { sessionId: id }))?.text).toBe('For the remote');

  let releaseLate!: () => void;
  const late = new Promise<void>(resolve => { releaseLate = resolve; });
  configureHost({ ...source, call: async (method, params, options) => {
    const result = await source.call(method, params, options);
    if (method === 'sessions.send') await late;
    return result;
  } });
  const second = (await source.call('sessions.create', create)).sessionId;
  const old = new ClientCommands();
  const notified = jest.fn();
  old.edit(draft(second), 'Late');
  old.subscribe(notified);
  const pending = old.execute(operationKey(machineKey, `send:${second}`), 'sessions.send', { sessionId: second, text: 'Late' }, at);
  old.dispose();
  const before = old.getSnapshot();
  notified.mockClear();
  releaseLate();
  expect(await pending).toBeUndefined();
  expect(old.getSnapshot()).toBe(before);
  expect(notified).not.toHaveBeenCalled();
});

test('a disposed runner cannot retry an old envelope against the newly configured source', async () => {
  const scheduler = createManualScheduler();
  const first = createMockHost({ scenario: 'demo', scheduler });
  configureHost(Object.assign(Object.create(first) as HostDataSource, {
    call: (async (method, params, options) => {
      await first.call(method, params, options);
      throw new HostError('Acknowledgment lost', { kind: 'disconnected', uncertain: true });
    }) as HostDataSource['call'],
  }));
  scheduler.advance(0);
  const client = new ClientCommands();
  const key = operationKey(machineKey, 'send:session-rich');
  await client.execute(key, 'sessions.send', { sessionId: 'session-rich', text: 'Only on the original source' }, at);
  expect(client.getSnapshot().operations.get(key)?.kind).toBe('uncertain');
  client.dispose();
  const second = createMockHost({ scenario: 'demo', scheduler });
  const call = jest.fn(second.call);
  configureHost(Object.assign(Object.create(second) as HostDataSource, { call }));
  scheduler.advance(0);
  await client.retry(key);
  expect(call).not.toHaveBeenCalled();
});

test('a disposed runner cannot consume a same-ID outbox entry on the next source', async () => {
  const scheduler = createManualScheduler();
  configureHost(createMockHost({ scenario: 'stress', scheduler }));
  const client = new ClientCommands();
  client.dispose();
  const second = createMockHost({ scenario: 'stress', scheduler });
  const retry = jest.fn(second.retry);
  configureHost(Object.assign(Object.create(second) as HostDataSource, { retry }));
  scheduler.advance(0);
  await client.retryOutbox(second.outbox[0]!.env ?? '', 'uncertain-demo');
  expect(retry).not.toHaveBeenCalled();
  expect(second.outbox).toHaveLength(1);
});

// Root E36, audit finding 2. Defect: retry state keyed by command id alone, so retrying machine B's
// command marks or resends machine A's entry with the same id.
test("retrying one machine's outbox entry leaves another machine's equal id untouched", async () => {
  const entries = [
    { commandId: 'same', method: 'sessions.send' as const, env: 'atlas', state: 'uncertain' as const },
    { commandId: 'same', method: 'sessions.send' as const, env: 'borealis', state: 'uncertain' as const },
  ];
  let release!: () => void;
  const retry = jest.fn(() => new Promise<void>(resolve => { release = resolve; }));
  const fake = (entry: (typeof entries)[number]) => ({ status: { kind: 'open', welcome: {} }, onStatus: () => () => {}, call: jest.fn(), subscribe: jest.fn(), onClientRequest: () => () => {}, outbox: [entry], onOutbox: () => () => {}, retry } as unknown as HostDataSource);
  serveMachines({ atlas: fake(entries[0]), borealis: fake(entries[1]) });
  const client = new ClientCommands();
  const retried = client.retryOutbox('borealis', 'same');
  expect(retry).toHaveBeenCalledWith('same', 'borealis');
  expect([...client.getSnapshot().outboxRetries.keys()]).toEqual([retryKey('borealis', 'same')]);
  expect(client.machineWork('atlas')).toEqual({ drafts: 0, pending: 0, uncertain: 1, queued: 0 });
  expect(client.machineWork('borealis')).toEqual({ drafts: 0, pending: 1, uncertain: 1, queued: 0 });
  release(); await retried;
  expect(client.getSnapshot().outboxRetries.size).toBe(0);
});

const QUEUED_IN = 'session-3';
const onDisk = (): QueuedSend[] => fakeFileSystem.files().filter(uri => uri.includes('/queued-sends/') && uri.endsWith('.json'))
  .map(uri => (JSON.parse(fakeFileSystem.readText(uri)!) as { send: QueuedSend }).send).sort((a, b) => a.queuedAt - b.queuedAt);
const sends = (world: ChatWorld) => world.called('sessions.send').concat(world.called('sessions.queue')) as { method: string; params: { text: string } }[];
async function reconnectingChat() {
  const world = await launchChat();
  await world.openChat(QUEUED_IN);
  await swipeBack();
  await settle(world.scheduler);
  await world.openChat(QUEUED_IN);
  await act(async () => { world.drop(); });
  return world;
}
async function queueText(world: ChatWorld, text: string) {
  await fireEvent.changeText(screen.getByLabelText('Message'), text);
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(world.scheduler);
}
async function relaunchUnreachable() {
  await screen.unmount();
  machineCaches.flush();
  disposeMachineData();
  const world = await launchChat({}, { unreachable: true });
  await world.openChat(QUEUED_IN);
  return world;
}
async function backOnline(world: ChatWorld) {
  await act(async () => { world.reconnect(); });
  await settle(world.scheduler);
  await settle(world.scheduler);
}
const rowOnDisk = (state: QueuedSend['state']) => expect(onDisk()).toMatchObject([{ state, sessionId: QUEUED_IN }]);

describe('queued sends in the chat', () => {
  afterEach(() => { fakeFileSystem.reset(); disposeMachineData(); });
  test('a queued message keeps its chat saved: relaunched while unreachable, with seven newer chats saved since, the chat shows its content and the message', async () => {
    const world = await launchChat();
    await world.openChat(QUEUED_IN);
    await act(async () => { world.drop(); });
    expect(readTranscript(DEMO, QUEUED_IN)).toBeUndefined();
    await queueText(world, 'Waiting with its chat');
    const kept = readTranscript(DEMO, QUEUED_IN)!;
    const asked = kept.session.session.blocks!.find(block => block.role === 'user') as { text: string };
    for (let index = 1; index <= 7; index++) saveTranscript(DEMO, { session: { ...kept.session, session: { ...kept.session.session, id: `newer-${index}` } } }, Date.now() + index);
    await relaunchUnreachable();
    expect(screen.getAllByText(asked.text).length).toBeGreaterThan(0);
    expect(screen.getAllByText('Waiting with its chat').length).toBeGreaterThan(0);
    expect(screen.getByText('Queued')).toBeOnTheScreen();
  });

  test('row: send while the machine is not open shows the message marked queued with Cancel, saved first, and sends nothing', async () => {
    const world = await reconnectingChat();
    await queueText(world, 'Ship it when you are back');
    rowOnDisk('queued');
    expect(screen.getAllByText('Ship it when you are back').length).toBeGreaterThan(0);
    expect(screen.getByText('Queued')).toBeOnTheScreen();
    expect(screen.getByRole('button', { name: 'Cancel' })).toBeOnTheScreen();
    expect(screen.getByLabelText('Message')).toHaveDisplayValue('');
    expect(sends(world)).toEqual([]);
  });

  test('row: app killed and relaunched while queued still shows it queued', async () => {
    const world = await reconnectingChat();
    await queueText(world, 'Survive a restart');
    await relaunchUnreachable();
    expect(screen.getAllByText('Survive a restart').length).toBeGreaterThan(0);
    expect(screen.getByText('Queued')).toBeOnTheScreen();
    rowOnDisk('queued');
  });

  test('row: machine opens with the same run id and status, so it is sent once with the saved command id and its file goes on acceptance', async () => {
    const world = await reconnectingChat();
    await queueText(world, 'Send on return');
    await backOnline(world);
    expect(sends(world).map(call => call.params.text)).toEqual(['Send on return']);
    expect(onDisk()).toEqual([]);
  });

  test('row: machine opens and the row differs, so the message is held with Send and Discard, and nothing is sent', async () => {
    const world = await reconnectingChat();
    await queueText(world, 'An instruction that went stale');
    await world.source.call('sessions.send', { sessionId: QUEUED_IN, text: 'Another device moved on' });
    await backOnline(world);
    expect(sends(world)).toEqual([]);
    rowOnDisk('held');
    expect(screen.getByText('Not sent. The conversation changed while this waited.')).toBeOnTheScreen();
    expect(screen.getByRole('button', { name: 'Send' })).toBeOnTheScreen();
    expect(screen.getByRole('button', { name: 'Discard' })).toBeOnTheScreen();
  });

  test('row: machine opens and the fresh list has no row for the session, so the entry is deleted with the conversation', async () => {
    const world = await reconnectingChat();
    await queueText(world, 'For a deleted session');
    const projectId = nativeClient.indexes.acquire(DEMO).getSnapshot().rows.find(row => row.id === QUEUED_IN)!.projectId;
    await world.source.call('sessions.delete', { projectId, sessionId: QUEUED_IN });
    await backOnline(world);
    expect(onDisk()).toEqual([]);
    expect(sends(world)).toEqual([]);
  });

  test('row: several messages to one conversation are sent in the order queued, the later ones into its queue', async () => {
    const world = await reconnectingChat();
    await queueText(world, 'First');
    await queueText(world, 'Second');
    expect(onDisk().map(send => send.method)[1]).toBe('sessions.queue');
    await backOnline(world);
    expect(sends(world).map(call => call.params.text)).toEqual(['First', 'Second']);
  });

  test('row: written to a socket, no answer, then relaunched shows the uncertain presentation with Retry under the same id, and nothing goes on its own', async () => {
    await reconnectingChat();
    machineCaches.queuedSends.put({ commandId: 'on-the-wire', environmentId: DEMO, sessionId: QUEUED_IN, method: 'sessions.send', params: { sessionId: QUEUED_IN, text: 'Maybe delivered' }, queuedAt: Date.now(), seen: { runId: null, status: 'idle' }, state: 'sent', sentAt: Date.now() });
    const world = await relaunchUnreachable();
    expect(screen.getByText('Message delivery not confirmed.')).toBeOnTheScreen();
    await backOnline(world);
    expect(sends(world)).toEqual([]);
    await fireEvent.press(screen.getByRole('button', { name: 'Retry original command' }));
    await settle(world.scheduler);
    expect(sends(world).map(call => call.params.text)).toEqual(['Maybe delivered']);
  });

  test('row: a sent entry older than the receipt window offers Discard and no Retry', async () => {
    const long = Date.now() - RECEIPT_WINDOW_MS - 1;
    await reconnectingChat();
    machineCaches.queuedSends.put({ commandId: 'too-old', environmentId: DEMO, sessionId: QUEUED_IN, method: 'sessions.send', params: { sessionId: QUEUED_IN, text: 'Ancient' }, queuedAt: long, seen: { runId: null, status: 'idle' }, state: 'sent', sentAt: long });
    await relaunchUnreachable();
    expect(screen.getByText('Message delivery not confirmed. Too old to retry.')).toBeOnTheScreen();
    expect(screen.queryByRole('button', { name: 'Retry original command' })).not.toBeOnTheScreen();
    await fireEvent.press(screen.getByRole('button', { name: 'Discard' }));
    expect(onDisk()).toEqual([]);
  });

  test('row: the daemon refuses it, so the refusal shows and the file goes when the user dismisses it', async () => {
    const world = await reconnectingChat();
    await queueText(world, 'x'.repeat(256001));
    await backOnline(world);
    expect(screen.getByText('prompt_chars=256000, asked for 256001')).toBeOnTheScreen();
    expect(onDisk()).toHaveLength(1);
    await fireEvent.press(screen.getByRole('button', { name: 'Dismiss' }));
    expect(onDisk()).toEqual([]);
  });

  test('row: Cancel removes the file and returns the text to an empty composer', async () => {
    const world = await reconnectingChat();
    await queueText(world, 'Take it back');
    await fireEvent.press(screen.getByRole('button', { name: 'Cancel' }));
    await settle(world.scheduler);
    expect(onDisk()).toEqual([]);
    expect(screen.getByLabelText('Message')).toHaveDisplayValue('Take it back');
    await queueText(world, 'Take it back');
    await fireEvent.changeText(screen.getByLabelText('Message'), 'Newer words');
    await fireEvent.press(screen.getByRole('button', { name: 'Cancel' }));
    expect(screen.getByLabelText('Message')).toHaveDisplayValue('Newer words');
  });

  test('row: a disconnected machine counts its queued messages in the confirmation and loses them', async () => {
    const world = await reconnectingChat();
    await queueText(world, 'Counted');
    const commands = new ClientCommands(undefined, undefined, nativeClient.queuedSends);
    expect(commands.machineWork(DEMO)).toMatchObject({ queued: 1 });
    await act(async () => { disposeMachineData(DEMO); });
    expect(onDisk()).toEqual([]);
    expect(commands.machineWork(DEMO)).toMatchObject({ queued: 0 });
  });

  test('row: attachments must have finished uploading before a queued message can carry them', async () => {
    const scheduler = createManualScheduler();
    const source = createMockHost({ scenario: 'demo', scheduler });
    let status: HostStatus | undefined;
    const listeners = new Set<(next: HostStatus) => void>();
    const host: HostDataSource = Object.assign(Object.create(source) as HostDataSource, {
      onStatus: (listener: (next: HostStatus) => void) => { listeners.add(listener); const off = source.onStatus(listener); return () => { listeners.delete(listener); off(); }; },
    });
    Object.defineProperty(host, 'status', { get: () => status ?? source.status });
    serveDemo(host);
    const index = nativeClient.indexes.acquire(DEMO);
    let client!: ClientCommands;
    function Chat() { client = useClientCommands(); return createElement(Composer, { editing: false, onEditDone() {}, onAccepted() {}, sheets: { model() {}, effort() {}, access: async () => undefined, open: async () => undefined, objective() {} } }); }
    await render(createElement(ChatHarness, { sessionId: QUEUED_IN } as Parameters<typeof ChatHarness>[0], createElement(Chat)));
    await settle(scheduler);
    await act(async () => { status = { kind: 'reconnecting', attempt: 1, lastError: { reason: 'unavailable', message: 'unreachable' }, nextRetryAt: null }; for (const listener of listeners) listener(status); });
    const key = draftKey(DEMO, { sessionId: QUEUED_IN });
    await act(async () => { client.edit(key, 'With a file'); client.addUpload(key, upload('pic'), () => {}); });
    expect(screen.getByRole('button', { name: 'Send' })).toBeDisabled();
    await act(async () => { client.updateUpload(key, 'pic', { state: 'ready', progress: 1, blobId: 'blob-pic' }); });
    await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
    expect(onDisk()).toMatchObject([{ params: { text: 'With a file', attachments: [{ blobId: 'blob-pic', name: 'pic.png' }] } }]);
    index.release();
  });

  test('row: a new session still needs an open machine', async () => {
    const world = await reconnectingChat();
    await act(async () => { navigationRef.navigate('NewSession', { machine: DEMO, projectId: 'project-minicode' }); });
    await settle(world.scheduler);
    await fireEvent.changeText(screen.getByLabelText('Message'), 'A new session');
    expect(screen.getByRole('button', { name: 'Send' })).toBeDisabled();
    expect(onDisk()).toEqual([]);
  });
});
