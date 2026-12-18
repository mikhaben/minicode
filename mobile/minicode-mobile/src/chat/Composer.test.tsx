import { act, fireEvent, render, screen } from '@testing-library/react-native';
import { AppState } from 'react-native';
import type { TestInstance } from 'test-renderer';
import { HostError, type HostDataSource, type HostStatus, type SubscriptionHandlers, type TopicParams } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { isKnownBlock } from '@minicode/protocol';
import { UNDO_SEND_DELAY_MS, type AccessMode } from '@minicode/core';
import { disposeMachineData } from '../data/sourceData';
import { updatePrefs } from '../data/prefs';
import type { ModelChoice } from '../sheets/ModelSheet';
import { ChatHarness, DEMO, openSession } from '../testing/chat';
import { counted, settle } from '../testing/home';
import { Composer, type ComposerSheets } from './Composer';
import { serveDemo } from '../testing/machines';
import { setup, welcome } from '../../../../packages/host/src/connector/socket.testHelpers';
import { RECONNECT_GRACE_MS } from '../app/hostRuntime';
import { nativeClient } from '../data/clientRuntime';
import { fakeFileSystem } from '../testing/fakeFileSystem';
import { describingHarnesses } from '../testing/harnessAccess';
import type { AccessSheetProps } from '../sheets/AccessSheet';

jest.mock('vitest', () => ({ vi: {} }), { virtual: true });

type Mock = ReturnType<typeof createMockHost>;
/** The demo daemon with a status the test can switch, recording calls. */
function world(wrap?: (source: Mock) => HostDataSource) {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  const recorded = counted(source);
  let status: HostStatus | undefined;
  const listeners = new Set<(status: HostStatus) => void>();
  const base = wrap ? wrap(source) : source;
  const host: HostDataSource = Object.assign(Object.create(base) as HostDataSource, { call: recorded.host.call, onStatus: (listener: (status: HostStatus) => void) => { listeners.add(listener); const off = source.onStatus(listener); return () => { listeners.delete(listener); off(); }; } });
  Object.defineProperty(host, 'status', { get: () => status ?? source.status });
  serveDemo(host);
  return { scheduler, source, ...recorded, setStatus(next: HostStatus) { status = next; for (const listener of listeners) listener(next); } };
}
const noSheets: ComposerSheets = { model: () => {}, effort: () => {}, access: async () => undefined, open: async () => undefined, objective: () => {} };
async function show(sessionId: string, scheduler: ReturnType<typeof createManualScheduler>, sheets = noSheets) {
  await render(<ChatHarness sessionId={sessionId}><Composer editing={false} onEditDone={() => {}} onAccepted={() => {}} sheets={sheets} /></ChatHarness>);
  await settle(scheduler);
}
async function type(text: string) { await fireEvent.changeText(screen.getByLabelText('Message'), text); }
async function press(name: string, scheduler: ReturnType<typeof createManualScheduler>) {
  await fireEvent.press(screen.getByRole('button', { name }));
  await settle(scheduler);
}

const currentState = Object.getOwnPropertyDescriptor(AppState, 'currentState')!;
beforeEach(() => {
  jest.useFakeTimers(); updatePrefs({ undoSend: false });
  Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true, writable: true });
});
afterEach(() => {
  fakeFileSystem.reset(); disposeMachineData(); updatePrefs({ followUp: 'steer' }); jest.runOnlyPendingTimers(); jest.useRealTimers();
  Object.defineProperty(AppState, 'currentState', currentState);
});

async function reconnectingComposer(sheets = noSheets, dropAtStart = true) {
  const wire = setup({ features: [] });
  const greeting = { ...welcome, environmentId: DEMO };
  const first = await wire.open(greeting);
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  const routed: HostDataSource = Object.assign(Object.create(source) as HostDataSource, {
    call: ((method, params, options) => method === 'sessions.send' || method === 'sessions.configure'
      ? wire.connector.call(method, params, options) : source.call(method, params, options)) as HostDataSource['call'],
    onStatus: wire.connector.onStatus,
  });
  Object.defineProperty(routed, 'status', { get: () => wire.connector.status });
  serveDemo(routed);
  updatePrefs({ undoSend: true });
  const index = nativeClient.indexes.acquire(DEMO);
  await show('session-2', scheduler, sheets);
  const drop = () => act(async () => { first.drop(); });
  if (dropAtStart) await drop();
  async function reopen() {
    let socket!: typeof first;
    await act(async () => {
      wire.clock.advance(250);
      socket = await wire.open(greeting);
      source.simulateReconnect();
    });
    await settle(scheduler);
    return socket;
  }
  return { ...wire, scheduler, greeting, drop, reopen, close: async () => { await screen.unmount(); index.release(); wire.connector.close(); } };
}
const queuedOnDisk = () => fakeFileSystem.files().filter(uri => uri.includes('/queued-sends/') && uri.endsWith('.json'))
  .map(uri => (JSON.parse(fakeFileSystem.readText(uri)!) as { send: { state: string; params: { text: string } } }).send);

test('reconnecting Send queues the message on this phone, empties the field and puts nothing on the socket', async () => {
  const w = await reconnectingComposer();
  try {
    await type('Send after welcome');
    expect(screen.getByRole('button', { name: 'Send' })).toBeEnabled();
    await press('Send', w.scheduler);
    expect(w.connector.status.kind).toBe('reconnecting');
    expect(screen.getByLabelText('Message')).toHaveDisplayValue('');
    expect(queuedOnDisk()).toMatchObject([{ state: 'queued', params: { sessionId: 'session-2', text: 'Send after welcome', followUp: 'steer' } }]);
    expect(w.sockets.flatMap(socket => socket.frames()).filter(frame => frame.method === 'sessions.send')).toEqual([]);
  } finally { await w.close(); }
});

test('messages sent while an open machine is checked after a return wait on this phone, then go once each in order', async () => {
  const w = await reconnectingComposer(noSheets, false);
  const appState = (state: string) => { for (const [type, listener] of jest.mocked(AppState.addEventListener).mock.calls) if (type === 'change') (listener as (next: string) => void)(state); };
  const sent = () => w.sockets.flatMap(socket => socket.frames()).filter(frame => frame.method === 'sessions.send' || frame.method === 'sessions.queue')
    .map(frame => [frame.method, (frame.params as { text: string }).text]);
  try {
    await act(async () => { appState('background'); });
    await type('First during the check');
    await press('Send', w.scheduler);
    await type('Second during the check');
    await press('Send', w.scheduler);
    expect(queuedOnDisk().map(send => [send.state, send.params.text])).toEqual(expect.arrayContaining([['queued', 'First during the check'], ['queued', 'Second during the check']]));
    expect(sent()).toEqual([]);
    await act(async () => { appState('active'); });
    await settle(w.scheduler);
    expect(sent()).toEqual([['sessions.send', 'First during the check']]);
    const phases = () => nativeClient.queuedSends!.getSnapshot().map(send => [send.method, (send.params as { text: string }).text, send.phase]);
    expect(phases()).toEqual([['sessions.send', 'First during the check', 'sending'], ['sessions.queue', 'Second during the check', 'queued']]);
    const socket = w.sockets.at(-1)!;
    const first = socket.frames().find(frame => frame.method === 'sessions.send')!;
    await act(async () => { socket.frame({ t: 'res', id: first.id, ok: { commandId: 'first', sessionId: 'session-2', revision: 99 } }); });
    await settle(w.scheduler);
    expect(phases()).toEqual([['sessions.send', 'First during the check', 'accepted'], ['sessions.queue', 'Second during the check', 'accepted']]);
    expect(sent()).toEqual([['sessions.send', 'First during the check']]);
  } finally { await w.close(); }
});

test.each(['grace ends', 'machine fails'] as const)('a queued message stays queued when %s and never reaches the socket', async ending => {
  const w = await reconnectingComposer();
  try {
    await type('  Keep my text\n');
    await press('Send', w.scheduler);
    if (ending === 'grace ends') await act(async () => { jest.advanceTimersByTime(RECONNECT_GRACE_MS); });
    else await act(async () => {
      w.clock.advance(250);
      await Promise.resolve(); await Promise.resolve();
      w.sockets.at(-1)!.drop(4401);
    });
    expect(queuedOnDisk()).toMatchObject([{ state: 'queued', params: { text: 'Keep my text' } }]);
    expect(w.connector.outbox).toEqual([]);
    expect(w.sockets.flatMap(socket => socket.frames()).filter(frame => frame.t === 'req' || frame.t === 'cancel')).toEqual([]);
  } finally { await w.close(); }
});

// Ruling 2026-10-23: a send whose call dropped before its receipt is an uncertain command like
// any other; Retry resends it under the same command id, which the machine's receipt dedupes.
// Defects: it is lost or resent on its own, Retry gives it a new id, or its text shows twice,
// or stays in the field once Retry was accepted.
test('a socket drop before the receipt leaves the send uncertain, and Retry resends it under its id', async () => {
  const w = await reconnectingComposer();
  try {
    await w.reopen();
    await type('Keep waiting for the connection');
    await press('Send', w.scheduler);
    const first = w.sockets.at(-1)!.frames().filter(frame => frame.method === 'sessions.send');
    expect(first).toHaveLength(1);
    await act(async () => { w.sockets.at(-1)!.drop(); jest.advanceTimersByTime(RECONNECT_GRACE_MS); });
    expect(screen.getByText(/Message delivery not confirmed/)).toBeOnTheScreen();
    expect(screen.queryByRole('button', { name: 'Undo send' })).not.toBeOnTheScreen();
    expect(screen.getByLabelText('Message')).toHaveDisplayValue('Keep waiting for the connection');
    let socket!: Awaited<ReturnType<typeof w.open>>;
    await act(async () => { w.connector.reconnect(); socket = await w.open(w.greeting); });
    expect(socket.frames().filter(frame => frame.method === 'sessions.send')).toEqual([]);
    await fireEvent.press(screen.getByRole('button', { name: 'Retry original command' }));
    await settle(w.scheduler);
    const retried = socket.frames().filter(frame => frame.method === 'sessions.send');
    expect(retried).toHaveLength(1);
    expect(retried[0]).toMatchObject({ commandId: first[0]!.commandId, params: first[0]!.params });
    await act(async () => { socket.frame({ t: 'res', id: retried[0]!.id, ok: { commandId: first[0]!.commandId, sessionId: 'session-2', revision: 99 } }); });
    await settle(w.scheduler);
    expect(screen.getByLabelText('Message')).toHaveDisplayValue('');
  } finally { await w.close(); }
});

test('a sent request whose socket drops stays uncertain even after the reconnect grace', async () => {
  const w = await reconnectingComposer();
  try {
    await w.reopen();
    await type('Already on the wire');
    await press('Send', w.scheduler);
    await act(async () => { jest.advanceTimersByTime(2000); });
    expect(w.sockets.at(-1)!.frames().filter(frame => frame.method === 'sessions.send')).toHaveLength(1);
    await act(async () => { w.sockets.at(-1)!.drop(); jest.advanceTimersByTime(RECONNECT_GRACE_MS); });
    expect(screen.getByRole('button', { name: 'Retry original command' })).toBeOnTheScreen();
    expect(screen.getByText(/Message delivery not confirmed/)).toBeOnTheScreen();
    expect(w.connector.outbox).toHaveLength(1);
    expect(screen.queryByRole('button', { name: 'Stop' })).not.toBeOnTheScreen();
    expect(w.sockets.flatMap(socket => socket.frames()).filter(frame => frame.method === 'sessions.cancel')).toEqual([]);
  } finally { await w.close(); }
});

test('a send with a changed access keeps its draft when tapped during a socket check', async () => {
  const w = await reconnectingComposer({ ...noSheets, access: async () => 'full-access' }, false);
  const checking = jest.spyOn(nativeClient.queuedSends!, 'holds').mockReturnValue(true);
  try {
    await press('Access: Supervised', w.scheduler);
    await type('Use the new access');
    await press('Send', w.scheduler);
    expect(screen.getByLabelText('Message')).toHaveDisplayValue('Use the new access');
    expect(w.sockets.flatMap(socket => socket.frames()).filter(frame => frame.method === 'sessions.configure' || frame.method === 'sessions.send')).toEqual([]);
  } finally { checking.mockRestore(); await w.close(); }
});

test('a changed access keeps Send unavailable while the machine is not open, so no configuration waits for it', async () => {
  const w = await reconnectingComposer({ ...noSheets, access: async () => 'full-access' }, false);
  try {
    await press('Access: Supervised', w.scheduler);
    await w.drop();
    await type('Use the new access');
    expect(screen.getByRole('button', { name: 'Send' })).toBeDisabled();
    expect(queuedOnDisk()).toEqual([]);
    await w.reopen();
    await settle(w.scheduler);
    expect(w.sockets.flatMap(socket => socket.frames()).filter(frame => frame.t === 'req' || frame.t === 'cancel')).toEqual([]);
    expect(screen.getByRole('button', { name: 'Send' })).toBeEnabled();
  } finally { await w.close(); }
});

// The daemon refuses a send only while a turn runs (`session_running`); a session left
// `interrupted` by a daemon stop takes the next message. Defect: Send stays disabled forever.
test('an interrupted session accepts the next message', async () => {
  const { scheduler, called } = world(source => Object.assign(Object.create(source) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => {
      if (topic !== 'session') return source.subscribe(topic, params, handlers, options);
      const session = handlers as SubscriptionHandlers<'session'>;
      return source.subscribe('session', params as TopicParams<'session'>, { ...session, snapshot: (sync, cursor) => session.snapshot(sync.kind === 'snapshot' ? { ...sync, value: { ...sync.value, status: 'interrupted' } } : sync, cursor) }, options);
    }) as HostDataSource['subscribe'],
  }));
  await show('session-rich', scheduler);
  await type('Continue from here');
  expect(screen.getByRole('button', { name: 'Send' })).toBeEnabled();
  await press('Send', scheduler);
  expect(called('sessions.send').map(call => call.params)).toEqual([{ sessionId: 'session-rich', text: 'Continue from here', followUp: 'steer' }]);
});

// D18, root D14. Defects: Stop missing while a turn runs, text sent with `sessions.send` (refused
// while running) instead of steering or queueing, or this iPhone's follow-up choice ignored.
test("busy and empty shows Stop for the current run; busy with text steers or queues per this phone's choice, and a queued message can be removed", async () => {
  const { scheduler, source, called } = world();
  await source.call('sessions.send', { sessionId: 'session-2', text: 'Start working' });
  const session = openSession('session-2');
  await show('session-2', scheduler, { ...noSheets, open: (async () => 'remove') as ComposerSheets['open'] });
  expect(screen.getByLabelText('Message').props.placeholder).toBe('Steer the running turn');
  expect(screen.getByRole('button', { name: 'Stop' })).toBeEnabled();
  await type('Also check the tests');
  await press('Send', scheduler);
  expect(called('sessions.steer').map(call => call.params)).toEqual([{ sessionId: 'session-2', text: 'Also check the tests' }]);
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('');
  await act(async () => { updatePrefs({ followUp: 'queue' }); });
  await settle(scheduler);
  expect(screen.getByLabelText('Message').props.placeholder).toBe('Queue a message');
  await type('Then write the summary');
  await press('Send', scheduler);
  expect(called('sessions.queue').map(call => call.params)).toEqual([{ sessionId: 'session-2', text: 'Then write the summary', followUp: 'queue' }]);
  await press('Then write the summary, actions', scheduler);
  expect(called('sessions.queue.remove')).toHaveLength(1);
  expect(screen.queryByText('Then write the summary')).not.toBeOnTheScreen();
  const runId = session.value()!.runId!;
  await press('Stop', scheduler);
  expect(called('sessions.cancel').map(call => call.params)).toEqual([{ sessionId: 'session-2', runId }]);
  session.release();
});

/** `session-2` running with the user's "Then write the summary" queued behind its turn; `answer` stands in for the daemon on `method`. */
async function queuedBehindRun(method: string, answer: (options?: { commandId?: string }) => unknown, sheets = noSheets) {
  const running = world();
  await running.source.call('sessions.send', { sessionId: 'session-2', text: 'Start working' });
  await running.source.call('sessions.queue', { sessionId: 'session-2', text: 'Then write the summary', followUp: 'queue' });
  const call = running.source.call.bind(running.source);
  running.source.call = (async (name, params, options) => name === method ? answer(options) : call(name, params, options)) as typeof running.source.call;
  const session = openSession('session-2');
  await show('session-2', running.scheduler, sheets);
  return { ...running, session };
}

function queueSheets(...answers: (string | undefined)[]) {
  const modes: string[] = [];
  const sheets = { ...noSheets, open: (async (kind: string, props: { mode: string }) => {
    if (kind !== 'queued-message') return;
    modes.push(props.mode);
    return answers.shift();
  }) as ComposerSheets['open'] };
  return { sheets, modes };
}

test('a steer locks editing only until Stop returns the queued message', async () => {
  const { sheets, modes } = queueSheets('steer');
  const { scheduler, session, called } = await queuedBehindRun('sessions.queue.steer', options => ({ commandId: options?.commandId ?? '', revision: 1, sessionId: 'session-2' }), sheets);
  await press('Then write the summary, actions', scheduler);
  expect(called('sessions.queue.steer')).toHaveLength(1);
  expect(screen.queryByText('Steering…')).not.toBeOnTheScreen();
  await press('Then write the summary, actions', scheduler);
  expect(modes).toEqual(['steer', 'force']);
  await press('Stop', scheduler);
  await press('Then write the summary, actions', scheduler);
  expect(modes.at(-1)).toBe('queued');
  await press('Resume the queue', scheduler);
  expect(session.value()!.status).toBe('running');
  await press('Then write the summary, actions', scheduler);
  expect(modes.at(-1)).toBe('steer');
  session.release();
});

// Owner report 2026-10-29: a Steer to Claude waiting for its next step showed a live Steer and
// opened Edit, which the daemon refused. Defect: a Steer the machine queued first and is already
// delivering (`followUp: "steer"`) reads as an ordinary queued line once this iPhone no longer
// holds the send that made it, as after the composer forgets it or the app restarts.
test('a Steer already being delivered opens only the force option without a send remembered here', async () => {
  const running = world();
  await running.source.call('sessions.send', { sessionId: 'session-2', text: 'Start working' });
  await running.source.call('sessions.queue', { sessionId: 'session-2', text: 'Look at the header too', followUp: 'steer' });
  await running.source.call('sessions.queue', { sessionId: 'session-2', text: 'Then write the summary', followUp: 'queue' });
  const session = openSession('session-2');
  const { sheets, modes } = queueSheets();
  await show('session-2', running.scheduler, sheets);
  expect(session.value()?.session.harness).toBe('claude');
  await press('Look at the header too, actions', running.scheduler);
  await press('Then write the summary, actions', running.scheduler);
  expect(modes).toEqual(['force', 'steer']);
  session.release();
});

// Defects: the daemon's `session_busy` refusal on a line it is already handing to the harness
// shows as an error under the composer instead of the line on its way; or other refusals vanish.
test('a queued message the daemon is already sending shows on its way, and other refusals still show', async () => {
  let refusal: HostError = new HostError('There is no running turn to steer', { wire: { code: 'conflict', reason: 'not_running', message: 'There is no running turn to steer', retryable: false, uncertain: false } });
  const { sheets, modes } = queueSheets('remove', 'remove');
  const { scheduler, session } = await queuedBehindRun('sessions.queue.remove', () => { throw refusal; }, sheets);
  await press('Then write the summary, actions', scheduler);
  expect(screen.getByText('There is no running turn to steer')).toBeOnTheScreen();
  const busy = 'this queued message is being prepared or delivered to the harness; wait for its delivery result';
  refusal = new HostError(busy, { wire: { code: 'busy', reason: 'session_busy', message: busy, retryable: false, uncertain: false } });
  await press('Then write the summary, actions', scheduler);
  await press('Then write the summary, actions', scheduler);
  expect(modes.at(-1)).toBe('force');
  expect(screen.queryByText(busy)).not.toBeOnTheScreen();
  session.release();
});

// Defects: Edit on a line the daemon is already sending hides it behind the `session_busy`
// refusal, touches the field's draft, or sends a release for a hold that never existed.
test('Edit on a queued message the daemon is already sending shows it on its way and leaves the field', async () => {
  const busy = 'this queued message is being prepared or delivered to the harness; wait for its delivery result';
  const { sheets, modes } = queueSheets('edit');
  const { scheduler, session, called } = await queuedBehindRun('sessions.queue.hold', () => {
    throw new HostError(busy, { wire: { code: 'busy', reason: 'session_busy', message: busy, retryable: false, uncertain: false } });
  }, sheets);
  await type('My own draft');
  await press('Then write the summary, actions', scheduler);
  await press('Then write the summary, actions', scheduler);
  expect(modes.at(-1)).toBe('force');
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('My own draft');
  expect(screen.queryByText(busy)).not.toBeOnTheScreen();
  expect(called('sessions.queue.release')).toHaveLength(0);
  session.release();
});

test.each(['steer', 'queue'] as const)('Stop stays reachable beside Send with a %s draft and leaves it intact', async followUp => {
  const { scheduler, source, called } = world();
  updatePrefs({ followUp });
  await source.call('sessions.send', { sessionId: 'session-2', text: 'Start working' });
  const session = openSession('session-2');
  try {
    await show('session-2', scheduler);
    expect(screen.getByRole('button', { name: 'Stop' })).toBeEnabled();
    await type('  Keep this follow-up\n');
    await fireEvent(screen.getByLabelText('Message'), 'selectionChange', { nativeEvent: { selection: { start: 2, end: 6 } } });
    expect(screen.getByRole('button', { name: 'Send' })).toBeEnabled();
    expect(screen.getByRole('button', { name: 'Stop' })).toBeEnabled();
    const runId = session.value()!.runId!;
    await press('Stop', scheduler);
    expect(called('sessions.cancel').map(call => call.params)).toEqual([{ sessionId: 'session-2', runId }]);
    expect(called('sessions.send')).toHaveLength(0);
    expect(called('sessions.steer')).toHaveLength(0);
    expect(called('sessions.queue')).toHaveLength(0);
    expect(screen.getByLabelText('Message')).toHaveDisplayValue('  Keep this follow-up\n');
    expect(screen.getByLabelText('Message').props.selection).toEqual({ start: 2, end: 6 });
    expect(screen.queryByRole('button', { name: 'Stop' })).not.toBeOnTheScreen();
    expect(screen.getByRole('button', { name: 'Send' })).toBeEnabled();
  } finally { session.release(); }
});

// Backend W24, D283. Defects: an idle session waiting on background work offers no Stop, Stop needs
// a run id the idle session doesn't have, stops without asking, or stays after the machine ends the work.
test.each([false, true])('a session waiting on background work shows Stop without a run id (draft=%s)', async filled => {
  const scheduler = createManualScheduler();
  const world = counted(createMockHost({ scenario: 'agents', scheduler }));
  serveDemo(world.host);
  const asked: unknown[] = [];
  const sheets: ComposerSheets = { ...noSheets, open: (async (kind: string, props: unknown) => { asked.push([kind, props]); return true; }) as ComposerSheets['open'] };
  await render(<ChatHarness sessionId="agent-wake" projectId="project-atlas"><Composer editing={false} onEditDone={() => {}} onAccepted={() => {}} sheets={sheets} /></ChatHarness>);
  await settle(scheduler);
  await type('Check the login page');
  expect(screen.getByRole('button', { name: 'Send' })).toBeEnabled();
  if (!filled) await type('');
  await press('Stop', scheduler);
  expect(asked).toEqual([['stop-all', { work: { agents: [], commands: ['pnpm dev'], kept: [] } }]]);
  expect(world.called('sessions.cancel').map(call => call.params)).toEqual([{ sessionId: 'agent-wake', agents: true }]);
  expect(screen.queryByRole('button', { name: 'Stop' })).not.toBeOnTheScreen();
  expect(screen.getByLabelText('Message')).toHaveDisplayValue(filled ? 'Check the login page' : '');
  if (filled) expect(screen.getByRole('button', { name: 'Send' })).toBeEnabled();
  else expect(screen.getByRole('button', { name: 'Send' })).toBeDisabled();
});

// Owner bug 2026-10-23, backend D283. Defects: an idle session whose agents work offers no Stop;
// Stop ends them without asking or without saying which; a declined sheet stops anyway; confirming
// stops only the session itself; Stop stays once its agents stopped.
test('an idle session whose agents work asks before Stop all, and Cancel leaves them running', async () => {
  const scheduler = createManualScheduler();
  const world = counted(createMockHost({ scenario: 'agents', scheduler }));
  serveDemo(world.host);
  const answers = [undefined, true];
  const asked: unknown[] = [];
  const sheets: ComposerSheets = { ...noSheets, open: (async (kind: string, props: unknown) => { asked.push([kind, props]); return answers.shift(); }) as ComposerSheets['open'] };
  await render(<ChatHarness sessionId="agent-parent" projectId="project-atlas"><Composer editing={false} onEditDone={() => {}} onAccepted={() => {}} sheets={sheets} /></ChatHarness>);
  await settle(scheduler);
  await press('Stop', scheduler);
  const work = { agents: ['Docs updater', 'Test writer', 'Fixture builder'], commands: [], kept: [] };
  expect(asked).toEqual([['stop-all', { work }]]);
  expect(world.called('sessions.cancel')).toEqual([]);
  await press('Stop', scheduler);
  expect(world.called('sessions.cancel').map(call => call.params)).toEqual([{ sessionId: 'agent-parent', agents: true }]);
  await settle(scheduler);
  expect(screen.queryByRole('button', { name: 'Stop' })).not.toBeOnTheScreen();
});

// Review H1 on iOS. Defect: the Stop that ended the running turn stays spent, so once the session
// is idle with its agents still working, Stop no longer offers Stop all.
test('after Stop ends a running turn whose agents work, the next Stop asks to stop them', async () => {
  const scheduler = createManualScheduler();
  const world = counted(createMockHost({ scenario: 'agents', scheduler }));
  serveDemo(world.host);
  const asked: unknown[] = [];
  const sheets: ComposerSheets = { ...noSheets, open: (async (kind: string, props: unknown) => { asked.push([kind, props]); return undefined; }) as ComposerSheets['open'] };
  await world.host.call('sessions.send', { sessionId: 'agent-parent', text: 'Keep going' });
  await render(<ChatHarness sessionId="agent-parent" projectId="project-atlas"><Composer editing={false} onEditDone={() => {}} onAccepted={() => {}} sheets={sheets} /></ChatHarness>);
  await settle(scheduler);
  await press('Stop', scheduler);
  expect(world.called('sessions.cancel').map(call => call.params)).toEqual([{ sessionId: 'agent-parent', runId: expect.any(String) }]);
  expect(asked).toEqual([]);
  await settle(scheduler);
  expect(screen.getByRole('button', { name: 'Stop' })).toBeEnabled();
  await press('Stop', scheduler);
  expect(asked).toEqual([['stop-all', { work: { agents: ['Docs updater', 'Test writer', 'Fixture builder'], commands: [], kept: [] } }]]);
  expect(world.called('sessions.cancel')).toHaveLength(1);
});

// D18, desktop backendSession.ts:438-448. Defects: the new model or access never reaches the
// daemon, or the message is sent before the session is reconfigured.
test('a model or access change calls sessions.configure before the next send', async () => {
  const { scheduler, calls } = world();
  let change!: (choice: ModelChoice) => void;
  const sheets: ComposerSheets = { model: props => { change = props.onChange; }, effort: () => {}, access: async () => 'full-access' as AccessMode, open: async () => undefined, objective: () => {} };
  await show('session-2', scheduler, sheets);
  await press('Model: Claude Opus 5.5', scheduler);
  await act(async () => change({ model: { id: 'codex:gpt-5.4', harness: 'codex', name: 'GPT-5.4' }, modelSettings: {} }));
  await press('Access: Supervised', scheduler);
  expect(screen.getByRole('button', { name: 'Access: Full access' })).toBeOnTheScreen();
  expect(calls.filter(call => call.method === 'sessions.configure')).toHaveLength(0);
  await type('Use the other model');
  await press('Send', scheduler);
  const writes = calls.filter(call => call.method === 'sessions.configure' || call.method === 'sessions.send');
  expect(writes).toEqual([
    { method: 'sessions.configure', params: { sessionId: 'session-2', harness: 'codex', model: 'codex:gpt-5.4', modelSettings: {}, runtimeMode: 'full-access' } },
    { method: 'sessions.send', params: { sessionId: 'session-2', text: 'Use the other model', followUp: 'steer' } },
  ]);
});

test('access shows the mode the harness applies, offers its modes, and keeps the pick across harness switches', async () => {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  const { host, calls } = counted(source, describingHarnesses(source));
  serveDemo(host);
  let change!: (choice: ModelChoice) => void;
  const asked: AccessSheetProps[] = [];
  const answers: (AccessMode | undefined)[] = ['auto', undefined];
  const sheets: ComposerSheets = { ...noSheets, model: props => { change = props.onChange; }, access: async props => { asked.push(props); return answers.shift(); } };
  await show('session-2', scheduler, sheets);
  await press('Access: Supervised', scheduler);
  expect(asked[0]).toEqual({ selected: 'supervised', modes: ['supervised', 'auto-accept-edits', 'auto', 'full-access'] });
  await press('Model: Claude Opus 5.5', scheduler);
  await act(async () => change({ model: { id: 'pi:default', harness: 'pi', name: 'Default' }, modelSettings: {} }));
  await press('Access: Supervised', scheduler);
  expect(asked[1]).toEqual({ selected: 'supervised', modes: ['supervised', 'auto-accept-edits', 'full-access'] });
  await press('Model: Default', scheduler);
  await act(async () => change({ model: { id: 'opencode:glm-5', harness: 'opencode', name: 'GLM 5' }, modelSettings: {} }));
  expect(screen.getByRole('button', { name: 'Access: Auto-accept edits' })).toBeOnTheScreen();
  await press('Model: GLM 5', scheduler);
  await act(async () => change({ model: { id: 'claude:opus-5-5', harness: 'claude', name: 'Claude Opus 5.5' }, modelSettings: {} }));
  expect(screen.getByRole('button', { name: 'Access: Auto' })).toBeOnTheScreen();
  await type('Carry on');
  await press('Send', scheduler);
  expect(calls.filter(call => call.method === 'sessions.configure').map(call => call.params)).toEqual([
    { sessionId: 'session-2', harness: 'claude', model: 'claude:opus-5-5', modelSettings: {}, runtimeMode: 'auto' },
  ]);
});

// D243. Defects: a harness switch picked during a turn waits for the turn or stops it, or the
// composer doesn't say the switch applies after the turn.
test('a harness switch during a turn reaches the machine at once and waits for the turn there', async () => {
  const { scheduler, source, called } = world();
  await source.call('sessions.send', { sessionId: 'session-2', text: 'Start working' });
  let change!: (choice: ModelChoice) => void;
  const sheets: ComposerSheets = { ...noSheets, model: props => { change = props.onChange; } };
  await show('session-2', scheduler, sheets);
  expect(screen.queryByText('Switches to Codex after this turn')).not.toBeOnTheScreen();
  await press('Model: Claude Opus 5.5', scheduler);
  await act(async () => change({ model: { id: 'codex:gpt-5.4', harness: 'codex', name: 'GPT-5.4' }, modelSettings: {} }));
  await type('Then use Codex');
  await press('Send', scheduler);
  expect(called('sessions.configure').map(call => call.params)).toEqual([{ sessionId: 'session-2', harness: 'codex', model: 'codex:gpt-5.4', modelSettings: {}, runtimeMode: 'supervised' }]);
  expect(called('sessions.cancel')).toHaveLength(0);
  expect(screen.getByText('Switches to Codex after this turn')).toBeOnTheScreen();
});

// Owner 2026-10-12 (shots 07, 08). Defects: blank lines or spaces typed around a message reach the
// transcript as part of the bubble, on a send, a steer or a queued follow-up; or a message of
// whitespace alone sends.
test('a send, a steer and a queued follow-up go without surrounding whitespace, and whitespace alone does not send', async () => {
  const { scheduler, source, called } = world();
  await show('session-rich', scheduler);
  await type(' \n  \n ');
  expect(screen.getByRole('button', { name: 'Send' })).toBeDisabled();
  await type('\n  can u count till 10 with 1s delay \n\n\n');
  await press('Send', scheduler);
  expect(called('sessions.send').map(call => (call.params as { text: string }).text)).toEqual(['can u count till 10 with 1s delay']);

  await source.call('sessions.send', { sessionId: 'session-2', text: 'Start working' });
  await show('session-2', scheduler);
  await type('\n\nAlso check the tests\n\n');
  await press('Send', scheduler);
  await act(async () => { updatePrefs({ followUp: 'queue' }); });
  await settle(scheduler);
  await type('  Then write the summary\n \n');
  await press('Send', scheduler);
  expect(called('sessions.steer').map(call => (call.params as { text: string }).text)).toEqual(['Also check the tests']);
  expect(called('sessions.queue').map(call => (call.params as { text: string }).text)).toEqual(['Then write the summary']);
});

// Root D14, part 1 B2.7. Defect: a send that leaves the choice to the machine's own setting, so a
// message the machine later queues follows another device's choice instead of this iPhone's.
test("a send carries this phone's follow-up choice", async () => {
  const { scheduler, called } = world();
  updatePrefs({ followUp: 'queue' });
  await show('session-rich', scheduler);
  await type('Look at the logs');
  await press('Send', scheduler);
  expect(called('sessions.send').map(call => call.params)).toEqual([{ sessionId: 'session-rich', text: 'Look at the logs', followUp: 'queue' }]);
});

// Part 1 B2.7: the machine stores the choice with each queued message. Defect: a queued message
// without it, which the machine would steer or hold per its own setting when the turn ends.
test('a queued message carries it', async () => {
  const { scheduler, source, called } = world();
  await source.call('sessions.send', { sessionId: 'session-2', text: 'Start working' });
  updatePrefs({ followUp: 'queue' });
  await show('session-2', scheduler);
  await type('Then the summary');
  await press('Send', scheduler);
  expect(called('sessions.queue').map(call => call.params)).toEqual([{ sessionId: 'session-2', text: 'Then the summary', followUp: 'queue' }]);
});

// R12, perf.md §5. Defects: an offline composer that still sends or drops the draft.
test('offline disables sending and keeps the draft', async () => {
  const { scheduler, setStatus, called } = world();
  await show('session-2', scheduler);
  await type('Write this later');
  await act(async () => setStatus({ kind: 'failed', reason: 'stopped', message: 'Offline' }));
  expect(screen.getByLabelText('Message').props.placeholder).toBe('Offline. Your draft stays here.');
  expect(screen.getByLabelText('Message').props.editable).toBe(false);
  expect(screen.getByRole('button', { name: 'Send' })).toBeDisabled();
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('Write this later');
  expect(called('sessions.send')).toHaveLength(0);
});

/** The demo daemon with `session-rich` on `harness`. */
function onHarness(harness: string, compacting = false, stopping = false) {
  return world(source => Object.assign(Object.create(source) as HostDataSource, {
    subscribe: ((topic, params, handlers, options) => {
      if (topic !== 'session') return source.subscribe(topic, params, handlers, options);
      const session = handlers as SubscriptionHandlers<'session'>;
      return source.subscribe('session', params as TopicParams<'session'>, { ...session, snapshot: (sync, cursor) => {
        if (sync.kind !== 'snapshot') return session.snapshot(sync, cursor);
        const { value } = sync;
        const blocks = value.session.blocks?.map(block => {
          if (!isKnownBlock(block) || block.role !== 'user' || !block.turn || block.turn.runId !== value.runId) return block;
          if (stopping) return { ...block, turn: { ...block.turn, stoppedBy: { kind: 'user' as const } } };
          return compacting ? { ...block, compaction: { origin: 'user' as const } } : block;
        });
        return session.snapshot({ ...sync, value: { ...value, session: { ...value.session, harness, blocks } } }, cursor);
      } }, options);
    }) as HostDataSource['subscribe'],
  }));
}

test('a queued bubble opens the actions sheet and a paused queue offers no steer', async () => {
  const claude = onHarness('claude');
  const opened: unknown[] = [];
  await show('session-rich', claude.scheduler, { ...noSheets, open: (async (_kind: string, props: unknown) => { opened.push(props); }) as ComposerSheets['open'] });
  expect(screen.getByText('Queue paused')).toBeOnTheScreen();
  expect(screen.getByText('Then check keyboard navigation.')).toBeOnTheScreen();
  expect(screen.queryByText('Force steer')).not.toBeOnTheScreen();
  expect(screen.queryByText('Steer')).not.toBeOnTheScreen();
  await press('Then check keyboard navigation., actions', claude.scheduler);
  expect(opened[0]).toMatchObject({ mode: 'queued' });
  expect(claude.called('sessions.queue.steer')).toHaveLength(0);
});

test('standalone compaction lets a later Codex bubble move first without steering the compact run', async () => {
  const world = onHarness('codex', true);
  await world.source.call('sessions.send', { sessionId: 'session-2', text: 'Start working' });
  for (const id of ['first', 'second']) await world.source.call('sessions.queue', { sessionId: 'session-2', text: id, followUp: 'queue' }, { commandId: id });
  const session = openSession('session-2');
  const opened: unknown[] = [];
  await show('session-2', world.scheduler, { ...noSheets, open: (async (_kind: string, props: unknown) => {
    opened.push(props);
    return opened.length === 2 ? 'move' : undefined;
  }) as ComposerSheets['open'] });
  expect(screen.queryByText('Steer')).not.toBeOnTheScreen();
  await press('first, actions', world.scheduler);
  await press('second, actions', world.scheduler);
  expect(opened[0]).toMatchObject({ mode: 'queued', movable: false });
  expect(opened[1]).toMatchObject({ mode: 'queued', movable: true });
  expect(world.called('sessions.queue.move').map(call => call.params)).toEqual([{ sessionId: 'session-2', queueId: 'second', beforeQueueId: 'first' }]);
  expect(world.called('sessions.queue.steer')).toHaveLength(0);
  session.release();
});

test('a force choice from a stale sheet cannot interrupt a replacement turn', async () => {
  const claude = onHarness('claude');
  const sessionId = 'session-2';
  await claude.source.call('sessions.send', { sessionId, text: 'Start working' });
  await claude.source.call('sessions.queue', { sessionId, text: 'Queued task', followUp: 'steer' }, { commandId: 'task' });
  const session = openSession(sessionId);
  let choose!: (action: string) => void;
  const sheet = new Promise<string>(resolve => { choose = resolve; });
  await show(sessionId, claude.scheduler, { ...noSheets, open: (() => sheet) as ComposerSheets['open'] });
  const runId = session.value()!.runId!;
  await press('Queued task, actions', claude.scheduler);
  await press('Stop', claude.scheduler);
  await press('Resume the queue', claude.scheduler);
  expect(session.value()!.runId).not.toBe(runId);
  await act(async () => { choose('force'); });
  await settle(claude.scheduler);
  expect(claude.called('sessions.queue.forceSteer')).toHaveLength(0);
  session.release();
});

test.each([false, true])('a force choice waiting behind another queue command respects a later Stop (cancel pending: %s)', async pending => {
  const { scheduler, source, called } = world();
  const sessionId = 'session-2';
  await source.call('sessions.send', { sessionId, text: 'Start working' });
  await source.call('sessions.queue', { sessionId, text: 'Pending steer', followUp: 'steer' });
  await source.call('sessions.queue', { sessionId, text: 'Remove this', followUp: 'queue' });
  let release!: () => void;
  const wait = new Promise<void>(resolve => { release = resolve; });
  let cancel!: () => void;
  const cancelled = new Promise<void>(resolve => { cancel = resolve; });
  const call = source.call.bind(source);
  source.call = (async (name, params, options) => {
    if (name === 'sessions.queue.remove') {
      await wait;
      if (pending) throw new HostError('Busy', { wire: { code: 'busy', reason: 'session_busy', message: 'Busy', retryable: false, uncertain: false } });
    }
    if (pending && name === 'sessions.cancel') await cancelled;
    return call(name, params, options);
  }) as typeof source.call;
  const session = openSession(sessionId);
  const { sheets, modes } = queueSheets('remove', 'force');
  await show(sessionId, scheduler, sheets);
  await press('Remove this, actions', scheduler);
  await press('Pending steer, actions', scheduler);
  expect(modes).toEqual(['steer', 'force']);
  await press('Stop', scheduler);
  await act(async () => { release(); });
  await settle(scheduler);
  expect(called('sessions.cancel')).toHaveLength(1);
  expect(called('sessions.queue.forceSteer')).toHaveLength(0);
  await act(async () => { cancel(); });
  await settle(scheduler);
  expect(called('sessions.queue.forceSteer')).toHaveLength(0);
  expect(session.value()!.session.queueStatus).toBe('paused');
  session.release();
});

test('a running turn already stopped by another device offers no Force steer', async () => {
  const claude = onHarness('claude', false, true);
  const sessionId = 'session-2';
  await claude.source.call('sessions.send', { sessionId, text: 'Start working' });
  await claude.source.call('sessions.queue', { sessionId, text: 'Pending steer', followUp: 'steer' });
  const session = openSession(sessionId);
  const { sheets, modes } = queueSheets('force');
  await show(sessionId, claude.scheduler, sheets);
  await press('Pending steer, actions', claude.scheduler);
  expect(modes).toEqual(['steering']);
  expect(claude.called('sessions.queue.forceSteer')).toHaveLength(0);
  session.release();
});

test.each([false, true])('a retained Claude steer can be forced from its sheet (compacting: %s)', async compacting => {
  const claude = onHarness('claude', compacting);
  await claude.source.call('sessions.send', { sessionId: 'session-2', text: 'Start working' });
  await claude.source.call('sessions.queue', { sessionId: 'session-2', text: 'Then write the summary', followUp: 'steer' }, { commandId: 'summary' });
  const session = openSession('session-2');
  const { sheets, modes } = queueSheets('force');
  await show('session-2', claude.scheduler, sheets);
  expect(screen.queryByText('Force steer')).not.toBeOnTheScreen();
  await press('Then write the summary, actions', claude.scheduler);
  expect(modes).toEqual([compacting ? 'stop' : 'force']);
  expect(claude.called('sessions.queue.forceSteer').map(entry => entry.params)).toEqual([{ sessionId: 'session-2', queueId: 'summary' }]);
  session.release();
});

// Defect: a message queued behind the running turn shows nowhere, or as a bubble, until the
// machine's queue holds it, then appears twice.
test('a message queued behind the running turn shows as its queue line from the tap', async () => {
  updatePrefs({ undoSend: true, followUp: 'queue' });
  const { scheduler, source } = world();
  await source.call('sessions.send', { sessionId: 'session-2', text: 'Start working' });
  const session = openSession('session-2');
  await show('session-2', scheduler);
  await type('Then the summary');
  await press('Send', scheduler);
  expect(screen.getByTestId('queue-pending')).toHaveTextContent('Then the summary');
  await settle(scheduler, UNDO_SEND_DELAY_MS);
  expect(screen.queryByTestId('queue-pending')).not.toBeOnTheScreen();
  expect(screen.getAllByText('Then the summary')).toHaveLength(1);
  expect(screen.getByRole('button', { name: 'Then the summary, actions' })).toBeOnTheScreen();
  session.release();
});

// Defects (M1): a Steer that will wait in the queue for Claude shows nowhere or as a bubble first
// and then jumps into the queue, or shows behind the messages it goes ahead of.
test('a Steer that waits for the harness shows first in the queue from the tap', async () => {
  updatePrefs({ undoSend: true, followUp: 'steer' });
  const claude = onHarness('claude');
  await claude.source.call('sessions.send', { sessionId: 'session-2', text: 'Start working' });
  await claude.source.call('sessions.queue', { sessionId: 'session-2', text: 'Then write the summary', followUp: 'queue' }, { commandId: 'summary' });
  const session = openSession('session-2');
  await show('session-2', claude.scheduler);
  await type('Also check Safari');
  await press('Send', claude.scheduler);
  const pending = screen.getByTestId('queue-pending');
  expect(pending).toHaveTextContent('Also check Safari');
  const rows: string[] = [];
  const walk = (node: TestInstance | string) => {
    if (typeof node === 'string') return;
    const row = node.props.testID === 'queue-pending' ? 'queue-pending' : node.props.accessibilityLabel === 'Then write the summary, actions' ? 'Then write the summary, actions' : undefined;
    if (row) rows.push(row);
    else node.children.forEach(walk);
  };
  walk(screen.getByTestId('queue'));
  expect(rows).toEqual(['queue-pending', 'Then write the summary, actions']);
  session.release();
});

test('Codex steering from a queued bubble sends its queue id', async () => {
  const codex = onHarness('codex');
  await codex.source.call('sessions.send', { sessionId: 'session-2', text: 'Start working' });
  await codex.source.call('sessions.queue', { sessionId: 'session-2', text: 'Check the tests', followUp: 'queue' }, { commandId: 'tests' });
  const session = openSession('session-2');
  const { sheets, modes } = queueSheets('steer');
  await show('session-2', codex.scheduler, sheets);
  await press('Check the tests, actions', codex.scheduler);
  expect(modes).toEqual(['steer']);
  expect(codex.called('sessions.queue.steer').map(entry => entry.params)).toEqual([{ sessionId: 'session-2', queueId: 'tests' }]);
  session.release();
});

// Mockup 05 · Crew `msgSheet`, 02 · Unfold's sheet. Defects: Edit leaves the message unheld so
// the daemon may send it mid-edit, takes over the field, sends a new message instead of saving
// this one, or never releases the hold.
test('a tapped queued message opens its actions; Edit holds it in its sheet and saves what the sheet returns', async () => {
  const { scheduler, called } = onHarness('claude');
  const opened: [string, unknown][] = [];
  const save = { action: 'save', text: 'Then check focus order.' } as const;
  // The edit sheet closes with its decision once the composer put it through (`decide`).
  await show('session-rich', scheduler, { ...noSheets, open: (async (kind: string, props: { decide?: (result: typeof save) => Promise<boolean> }) => {
    opened.push([kind, props]);
    if (kind === 'queued-message') return 'edit';
    return await props.decide!(save) ? save : undefined;
  }) as ComposerSheets['open'] });
  await type('My own draft');
  await press('Then check keyboard navigation., actions', scheduler);
  expect(opened[0]).toEqual(['queued-message', expect.objectContaining({ text: 'Then check keyboard navigation.', clearable: false, mode: 'queued' })]);
  expect(opened[1]).toEqual(['queued-edit', expect.objectContaining({ machineKey: DEMO, sessionId: 'session-rich', queueId: 'queued-demo', decide: expect.any(Function) })]);
  expect(called('sessions.queue.hold').map(call => call.params)).toEqual([{ sessionId: 'session-rich', queueId: 'queued-demo' }]);
  expect(called('sessions.queue.update').map(call => call.params)).toEqual([{ sessionId: 'session-rich', queueId: 'queued-demo', text: 'Then check focus order.', expected: { text: 'Then check keyboard navigation.' } }]);
  expect(called('sessions.queue.release').map(call => call.params)).toEqual([{ sessionId: 'session-rich', queueId: 'queued-demo' }]);
  expect(called('sessions.send')).toHaveLength(0);
  expect(screen.getByText('Then check focus order.')).toBeOnTheScreen();
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('My own draft');
});
