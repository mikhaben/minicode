import { AppState } from 'react-native';
import { machineStatus } from '../app/hostRuntime';
import { host, type HostDataSource } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { HostSession, SessionSync } from '@minicode/protocol';
import { ClientCommands, draftKey, emptyDraft, firstMessageOf, operationKey, returnedKey, type ClientSnapshot } from './commands';
import { disposeSessionStore } from './sessionStore';
import { loadPrefsSync, updatePrefs } from './prefs';
import { DEMO } from '../testing/chat';
import { serveMachines as serve } from '../testing/machines';

jest.mock('vitest', () => ({ vi: {} }), { virtual: true });

let client: ClientCommands;
beforeEach(() => {
  jest.useFakeTimers(); loadPrefsSync(); updatePrefs({ undoSend: true });
  Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true, writable: true });
});
// The store's frame batch must flush under fake timers, or the next test's session updates wait on a frame that never comes.
afterEach(() => { client?.dispose(); disposeSessionStore(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

async function settle() { for (let turn = 0; turn < 30; turn++) await Promise.resolve(); }
const heldIn = (snapshot: ClientSnapshot, sessionId: string) => [...snapshot.holds.values()].find(hold => hold.sessionId === sessionId);
const refused = { code: 'unavailable' as const, message: 'The model is unavailable', retryable: false, uncertain: false };

/**
 * `refuse` makes the machine's session read every held message as refused, as at its window's end;
 * `first` leaves the session without a message, so the next one is its first; `ask` makes it an
 * Inbox Ask; `saved` gives it a saved draft.
 */
async function world({ refuse = false, first = false, ask = false, saved = false } = {}) {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  scheduler.advance(0);
  const created = await source.call('sessions.create', {
    projectId: 'project-minicode', harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised', ...(first ? {} : { initialMessage: { text: 'Start' } }),
    ...(ask ? { presentation: { inboxAsk: { key: 'github:pr:1', provider: 'github', title: 'Fix the sidebar', url: 'https://example.com/pr/1' } } } : {}),
  });
  scheduler.advance(60_000);
  // The mock's first turn waits on an approval; stopped, the session takes a new message as the daemon would.
  if (!first) { await source.call('sessions.cancel', { sessionId: created.sessionId }); scheduler.advance(0); }
  if (saved) await source.call('sessions.draft', { sessionId: created.sessionId, text: 'Saved for later' });
  const requests: { method: string; commandId?: string; params: Record<string, unknown> }[] = [];
  const mark = (sync: SessionSync): SessionSync => !refuse || (sync.kind !== 'snapshot' && sync.kind !== 'delta') ? sync
    : { ...sync, value: { ...sync.value, session: { ...sync.value.session, sending: sync.value.session.sending?.map(entry => ({ ...entry, refused })) } } } as SessionSync;
  const decorated: HostDataSource = { ...source, call: async (method, params, options) => {
    requests.push({ method, commandId: options?.commandId, params: params as Record<string, unknown> });
    return source.call(method, params, options);
  }, subscribe: ((topic, params, handlers, options) => topic !== 'session' ? source.subscribe(topic, params, handlers, options)
    : source.subscribe(topic, params, { ...handlers, snapshot: (sync, cursor) => handlers.snapshot(mark(sync as SessionSync) as never, cursor), event: (sync, cursor) => handlers.event(mark(sync as SessionSync) as never, cursor) } as typeof handlers, options)) as HostDataSource['subscribe'] };
  serve({ [DEMO]: decorated });
  expect(machineStatus(DEMO).kind).toBe('open');
  client = new ClientCommands();
  const sessionId = created.sessionId;
  const draft = draftKey(DEMO, { sessionId });
  const send = operationKey(DEMO, `send:${sessionId}`);
  const stage = (dispatch?: (commandId: string) => Promise<void>) => client.stageSend(send, {
    machine: DEMO, draftKey: draft, draft: client.getSnapshot().drafts.get(draft) ?? emptyDraft, message: { sessionId, text: client.getSnapshot().drafts.get(draft)?.text.trim() ?? '' },
    dispatch: dispatch ?? (async commandId => {
      const text = client.getSnapshot().drafts.get(draft)?.text.trim() ?? '';
      await client.execute(send, 'sessions.send', { sessionId, text }, { machine: DEMO, draftRevision: client.getSnapshot().drafts.get(draft)?.revision, commandId });
    }),
  });
  /** Delivers the machine's session updates through the store's frame batch. */
  const sync = async () => { await settle(); scheduler.advance(0); await settle(); jest.advanceTimersByTime(50); await settle(); };
  return { scheduler, requests, sessionId, draft, send, stage, sync, heldId: () => heldIn(client.getSnapshot(), sessionId)?.commandId };
}

// Defect: a tap does not read as sending until the machine answers, so Home and the chat idle for the
// whole Undo window, or the window is held on the phone instead of the machine (D276).
test('a tap is staged at once and the machine holds the message for the Undo window', async () => {
  const w = await world();
  client.edit(w.draft, 'Ship it');
  expect(w.stage()).toBe(true);
  expect(client.getSnapshot().dispatching.has(w.send)).toBe(true);
  await settle();
  const sent = w.requests.find(request => request.method === 'sessions.send');
  expect(sent?.params).toMatchObject({ sessionId: w.sessionId, text: 'Ship it', undoMs: 2500 });
  expect(client.getSnapshot().dispatching.has(w.send)).toBe(false);
  // Ruling 7: the ring runs on this phone's clock from the receipt, for the window the machine took.
  expect(heldIn(client.getSnapshot(), w.sessionId)).toMatchObject({ commandId: sent?.commandId, opKey: w.send, heldAt: Date.now(), undoMs: 2500 });
  expect(client.getSnapshot().drafts.get(w.draft)?.text).toBe('');
});

// Defect: with Undo send off the message waits on the phone, or still carries a window.
test('with Undo send off the message goes at once and nothing is held', async () => {
  updatePrefs({ undoSend: false });
  const w = await world();
  client.edit(w.draft, 'Now');
  w.stage();
  await settle();
  expect(w.requests.find(request => request.method === 'sessions.send')?.params).not.toHaveProperty('undoMs');
  expect(client.getSnapshot().holds.size).toBe(0);
});

// Defect: Undo returns a different draft, or the machine still sends the message after Undo.
test('Undo takes the message back from the machine and returns the draft it was sent from', async () => {
  const w = await world();
  client.edit(w.draft, 'Ship it');
  w.stage();
  await settle();
  const commandId = w.heldId()!;
  await client.undoSending(DEMO, w.sessionId, commandId, { text: '', attachments: [] });
  expect(w.requests.find(request => request.method === 'sessions.undoSend')).toMatchObject({ params: { sessionId: w.sessionId, messageId: commandId } });
  expect(client.getSnapshot().drafts.get(w.draft)?.text).toBe('Ship it');
  expect(client.getSnapshot().holds.size).toBe(0);
  expect(client.getSnapshot().operations.has(w.send)).toBe(false);
  w.scheduler.advance(3000);
  await settle();
  expect(client.getSnapshot().drafts.get(w.draft)?.text).toBe('Ship it');
});

// Defect: Undo after the window ended reports a failure, or drops the message it already sent.
test('Undo after the machine sent the message keeps it sent and ends its hold', async () => {
  const w = await world();
  client.edit(w.draft, 'Sent');
  w.stage();
  await settle();
  const commandId = w.heldId()!;
  w.scheduler.advance(2500);
  await settle();
  await client.undoSending(DEMO, w.sessionId, commandId, { text: '', attachments: [] });
  expect(client.getSnapshot().holds.has(commandId)).toBe(false);
  expect(client.getSnapshot().drafts.get(w.draft)?.text).toBe('');
});

// Defect (owner 2026-10-31): Undo keeps what was typed during its window, joined to the message it brings back.
test('Undo replaces what was typed after the send with the message', async () => {
  const w = await world();
  client.edit(w.draft, 'Ship it');
  w.stage();
  await settle();
  client.edit(w.draft, 'Next');
  await client.undoSending(DEMO, w.sessionId, w.heldId()!, { text: '', attachments: [] }, undefined, true);
  expect(client.getSnapshot().drafts.get(w.draft)?.text).toBe('Ship it');
});

// Rulings 2 and 4. Defects: a refusal gives this device's draft back on its own, takes the message off
// the machine before anyone chose, or leaves this device's hold (and its Undo) standing.
test('a refused message ends the hold and stays on the machine, giving nothing back on its own', async () => {
  const w = await world({ refuse: true });
  client.edit(w.draft, 'Ship it');
  w.stage();
  await settle();
  await w.sync();
  expect(client.getSnapshot().holds.size).toBe(0);
  expect(client.getSnapshot().drafts.get(w.draft)?.text).toBe('');
  expect(w.requests.some(request => request.method === 'sessions.undoSend')).toBe(false);
});

// Ruling 4. Defects: Edit on a device that didn't send the message overwrites what it typed, or
// leaves the message on the machine; Remove gives a draft back.
test('Edit of a refused message on any device takes it off the machine and keeps what was typed; Remove gives nothing back', async () => {
  const w = await world({ refuse: true });
  const other = new ClientCommands();
  try {
    client.edit(w.draft, 'Ship it');
    w.stage();
    await settle();
    const commandId = w.requests.find(request => request.method === 'sessions.send')!.commandId!;
    await w.sync();
    other.edit(w.draft, 'Typed elsewhere');
    await other.undoSending(DEMO, w.sessionId, commandId, { text: 'Ship it', attachments: [] });
    expect(w.requests.filter(request => request.method === 'sessions.undoSend')).toEqual([expect.objectContaining({ params: { sessionId: w.sessionId, messageId: commandId } })]);
    expect(other.getSnapshot().drafts.get(w.draft)?.text).toBe('Ship it\nTyped elsewhere');

    client.edit(w.draft, 'Second');
    w.stage();
    await settle();
    const second = w.requests.filter(request => request.method === 'sessions.send').at(-1)!.commandId!;
    await w.sync();
    await client.undoSending(DEMO, w.sessionId, second, undefined);
    expect(client.getSnapshot().drafts.get(w.draft)?.text).toBe('');
  } finally { other.dispose(); }
});

// Ruling 5, D9. Defects: a create's first message, taken back, stays in a chat whose session the
// machine deleted; a message sent into a session made before it (an Inbox Ask, a saved draft) leaves its chat.
test("a create's first message goes back to its project's page with its draft; one into an earlier session stays", async () => {
  const w = await world({ first: true });
  client.edit(w.draft, 'Ship it');
  w.stage();
  await settle();
  await client.undoSending(DEMO, w.sessionId, w.heldId()!, { text: 'Ship it', attachments: [] }, { projectId: 'project-minicode' });
  expect(client.getSnapshot().drafts.get(draftKey(DEMO, { projectId: 'project-minicode' }))?.text).toBe('Ship it');
  expect(client.getSnapshot().returned.get(returnedKey(DEMO, w.sessionId))).toBe('project-minicode');
  const value = { projectId: 'project-minicode', autoWorktreeBranch: 'mc/abcd', session: { cwd: '/worktree', blocks: [] } } as unknown as HostSession;
  expect(firstMessageOf(value, { created: true })).toEqual({ projectId: 'project-minicode', worktree: '/worktree' });
  expect(firstMessageOf(value, {})).toBeUndefined();
});

// Ruling 2, two devices. Defects: after another device takes this device's held message back, the
// hold (its Undo, its lock) stays, or its draft comes back here.
test('a hold ends when another device takes its message back, and nothing comes back here', async () => {
  const w = await world();
  client.edit(w.draft, 'Ship it');
  w.stage();
  await settle();
  const commandId = w.heldId()!;
  await host.call('sessions.undoSend', { sessionId: w.sessionId, messageId: commandId }, { env: DEMO });
  await w.sync();
  expect(client.getSnapshot().holds.size).toBe(0);
  expect(client.getSnapshot().drafts.get(w.draft)?.text).toBe('');
});

// Item 3. Defect: a hold lingers, or goes, only while the chat is open; it ends when the machine takes the message.
test('a hold ends when the machine takes its message, with no chat open', async () => {
  const w = await world();
  client.edit(w.draft, 'Ship it');
  w.stage();
  await settle();
  expect(client.getSnapshot().holds.size).toBe(1);
  await w.sync();
  expect(client.getSnapshot().holds.size).toBe(1);
  w.scheduler.advance(2500);
  await w.sync();
  expect(client.getSnapshot().holds.size).toBe(0);
  expect(client.getSnapshot().drafts.get(w.draft)?.text).toBe('');
});

// Ruling 7. Defects: a new session's first message gets a fresh window after its worktree was made,
// so Undo outlasts the tap's window; or a plain send's window is cut.
test("a worktree first message carries what is left of the tap's window", async () => {
  const w = await world();
  const key = operationKey(DEMO, 'create:project-minicode');
  client.stageSend(key, {
    machine: DEMO, draftKey: draftKey(DEMO, { projectId: 'project-minicode' }), draft: emptyDraft, message: { sessionId: '', text: 'First' },
    dispatch: async commandId => {
      jest.advanceTimersByTime(700);
      await client.execute(key, 'sessions.create', { projectId: 'project-minicode', harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised', autoWorktreeBranch: 'mc/abcd1234', initialMessage: { text: 'First' } }, { machine: DEMO, commandId });
    },
  });
  await settle();
  expect(w.requests.find(request => request.method === 'sessions.create')?.params).toMatchObject({ initialMessage: { text: 'First', undoMs: 1800 } });
});

// Defect (M1): a send that first needs sessions.configure reads as sending from the tap, and the
// window only starts once the send is admitted.
test('a send that first needs configure is staged from the tap until the machine admits it', async () => {
  const w = await world();
  client.edit(w.draft, 'Switch then send');
  let release!: () => void;
  const configured = new Promise<void>(resolve => { release = resolve; });
  w.stage(async commandId => {
    await configured;
    await client.execute(w.send, 'sessions.send', { sessionId: w.sessionId, text: 'Switch then send' }, { machine: DEMO, commandId });
  });
  await settle();
  expect(client.getSnapshot().dispatching.has(w.send)).toBe(true);
  expect(w.requests.some(request => request.method === 'sessions.send')).toBe(false);
  release();
  await settle();
  expect(client.getSnapshot().dispatching.has(w.send)).toBe(false);
  expect(heldIn(client.getSnapshot(), w.sessionId)).toBeDefined();
});
