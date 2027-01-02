import 'expo';
import './runtime';
import { BACKGROUND_RECONNECT_MS, CONNECTING_SHOWN_AFTER_MS, closeHostRuntime, machineConnection, machineProbing, onMachineProbing, QUICK_PROBE_MS, RECONNECT_GRACE_MS, reconnectMachine, setMachines, startHostRuntime } from './hostRuntime';
import { host } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { PairedHost } from '@minicode/host/pairing';
import { AppState } from 'react-native';
import { addNetworkStateListener, getNetworkStateAsync } from 'expo-network';

jest.mock('expo', () => ({ ...jest.requireActual<object>('expo'), requireOptionalNativeModule: () => null }));

class Socket {
  static all: Socket[] = [];
  binaryType = 'arraybuffer' as const; readyState = 0; closed = false; sent: string[] = [];
  onopen: (() => void) | null = null; onmessage: ((event: { data: string }) => void) | null = null;
  onclose: ((event: { code: number; reason: string }) => void) | null = null; onerror: (() => void) | null = null;
  readonly headers?: Record<string, string>;
  constructor(readonly url: string, readonly protocols: string[] = [], options?: { headers?: Record<string, string> }) { this.headers = options?.headers; Socket.all.push(this); }
  send(data: string) { this.sent.push(data); }
  close() { this.readyState = 3; this.closed = true; }
  frames() { return this.sent.map(data => JSON.parse(data) as Record<string, unknown>); }
  frame(value: unknown) { this.onmessage?.({ data: JSON.stringify(value) }); }
  drop() { this.readyState = 3; this.onclose?.({ code: 1006, reason: '' }); }
  refuse() { this.readyState = 3; this.onerror?.(); this.onclose?.({ code: 1006, reason: '' }); }
}
const originalFetch = globalThis.fetch;
const originalSocket = globalThis.WebSocket;
const paired = (environmentId: string): PairedHost => ({ deviceId: `phone-${environmentId}`, deviceToken: 'token', environmentId, baseUrl: `https://${environmentId}.test`, name: `${environmentId}.test` });
const socketsOf = (environmentId: string) => Socket.all.filter(socket => socket.url.startsWith(`wss://${environmentId}.test/`));
const lastSocket = (environmentId: string) => socketsOf(environmentId).at(-1)!;
const flush = () => jest.advanceTimersByTimeAsync(0);
const directDials = () => Socket.all.filter(socket => socket.headers !== undefined).length;
const dials = () => jest.mocked(globalThis.fetch).mock.calls.length + directDials();
async function welcome(environmentId: string) {
  const scheduler = createManualScheduler();
  const mock = createMockHost({ scenario: 'empty', environmentId, scheduler });
  scheduler.advance(0);
  if (mock.status.kind !== 'open') throw new Error('Fixture not ready');
  await flush();
  const socket = lastSocket(environmentId);
  socket.readyState = 1; socket.onopen?.();
  socket.frame({ t: 'welcome', ...mock.status.welcome });
  await flush();
  return socket;
}
beforeEach(() => {
  jest.useFakeTimers();
  Socket.all = [];
  globalThis.WebSocket = Socket as unknown as typeof WebSocket;
  globalThis.fetch = jest.fn(async () => ({ status: 200, json: async () => ({ ticket: 'ticket' }) })) as unknown as typeof fetch;
  startHostRuntime();
});
afterEach(() => { closeHostRuntime(); jest.restoreAllMocks(); jest.useRealTimers(); globalThis.fetch = originalFetch; globalThis.WebSocket = originalSocket; });

test('production phone retries cap at 10 seconds', async () => {
  jest.spyOn(Math, 'random').mockReturnValue(1);
  globalThis.fetch = jest.fn(async () => { throw new Error('offline'); }) as unknown as typeof fetch;
  setMachines([paired('a')]);
  await flush();
  expect([directDials(), jest.mocked(globalThis.fetch).mock.calls.length]).toEqual([1, 0]);
  lastSocket('a').refuse();
  for (const delay of [250, 500, 1_000, 2_000, 4_000, 8_000, 10_000, 10_000]) {
    const status = machineConnection('a')!.status;
    expect(status).toMatchObject({ kind: 'reconnecting', nextRetryAt: Date.now() + delay });
    const before = dials();
    await jest.advanceTimersByTimeAsync(delay - 1);
    expect(dials()).toBe(before);
    await jest.advanceTimersByTimeAsync(1);
    expect(dials()).toBe(before + 1);
  }
  expect([directDials(), jest.mocked(globalThis.fetch).mock.calls.length]).toEqual([1, 8]);
});

test('only a reconnecting machine opening wakes another machine waiting for its retry', async () => {
  setMachines([paired('a'), paired('b')]);
  const b = await welcome('b');
  b.drop();
  const a = await welcome('a');
  expect(socketsOf('b')).toHaveLength(1);
  a.drop();
  reconnectMachine('a');
  await welcome('a');
  expect(socketsOf('b')).toHaveLength(2);
  expect(machineConnection('b')?.status.kind).toBe('reconnecting');
});

test('a machine reconnecting in the background does not wake suspended machines', async () => {
  setMachines([paired('a'), paired('b')]);
  const a = await welcome('a'), b = await welcome('b');
  a.drop(); b.drop();
  const appState = jest.mocked(AppState.addEventListener).mock.calls.at(-1)![1] as (state: string) => void;
  appState('background');
  reconnectMachine('a');
  await welcome('a');
  expect(socketsOf('b')).toHaveLength(1);
  await jest.advanceTimersByTimeAsync(30_000);
  expect(socketsOf('b')).toHaveLength(1);
  appState('active'); await flush();
  expect(socketsOf('b')).toHaveLength(2);
});

// Defect: adding a machine replaces the runtime's one connection (a source switch), so pairing a
// second machine or connecting a third closes the machines already open.
test('pairing a second machine keeps the first connection open', async () => {
  setMachines([paired('a')]);
  const a = await welcome('a');
  setMachines([paired('a'), paired('b')]);
  const b = await welcome('b');
  expect(a.closed).toBe(false);
  expect([machineConnection('a')?.status.kind, machineConnection('b')?.status.kind]).toEqual(['open', 'open']);
  const before = { a: machineConnection('a'), b: machineConnection('b') };
  setMachines([paired('a'), paired('b'), paired('c')]);
  await welcome('c');
  expect([a.closed, b.closed]).toEqual([false, false]);
  expect([socketsOf('a'), socketsOf('b')]).toEqual([[a], [b]]);
  expect({ a: machineConnection('a'), b: machineConnection('b') }).toEqual(before);
  expect(machineConnection('c')?.status.kind).toBe('open');
  expect(JSON.parse(a.sent[0]).features).toEqual(expect.arrayContaining(['gateway-stream-v1', 'session-append-v1']));
});

// Defect: a drop ends the machine's subscriptions (the router's fail mode), so Home and Chat stop
// updating after a network blip; or the foreground hook wakes only one machine's connector.
test('a subscription survives a drop and resumes', async () => {
  setMachines([paired('a'), paired('b')]);
  const a = await welcome('a');
  const b = await welcome('b');
  const events: string[] = [], end = jest.fn();
  host.subscribe('skills', {}, { snapshot: (_, cursor) => events.push(`snap ${cursor}`), event: (_, cursor) => events.push(`evt ${cursor}`), end }, { env: 'a' });
  await flush();
  const sub = a.frames().find(frame => frame.t === 'sub' && frame.topic === 'skills')!;
  a.frame({ t: 'snap', id: sub.id, cursor: 'c1', data: { skills: [], truncated: false } });
  await flush();
  a.drop(); b.drop();
  await flush();
  expect(machineConnection('a')?.status.kind).toBe('reconnecting');
  expect(machineConnection('a')?.lastSeen).toBeDefined();
  const appState = jest.mocked(AppState.addEventListener).mock.calls.at(-1)![1] as (state: string) => void;
  appState('active');
  const replacement = await welcome('a');
  expect(socketsOf('b')).toHaveLength(2);
  const resumed = replacement.frames().find(frame => frame.t === 'sub' && frame.topic === 'skills')!;
  expect(resumed).toMatchObject({ cursor: 'c1', env: 'a' });
  replacement.frame({ t: 'evt', id: resumed.id, cursor: 'c2', data: { skills: [], truncated: false } });
  await flush();
  expect(events).toEqual(['snap c1', 'evt c2']);
  expect(end).not.toHaveBeenCalled();
});

// Owner policy RECONNECT_GRACE_MS. Defects: a drop reads as offline at once, the grace never ends,
// or each backoff retry starts a new grace so the offline warning never shows.
test('a drop is a 10 s grace, then offline, and backoff retries keep it offline', async () => {
  setMachines([paired('a')]);
  const a = await welcome('a');
  expect(machineConnection('a')).toMatchObject({ status: { kind: 'open' }, grace: false });
  globalThis.fetch = jest.fn(async () => { throw new Error('offline'); }) as unknown as typeof fetch;
  a.drop();
  await flush();
  expect(machineConnection('a')).toMatchObject({ status: { kind: 'reconnecting' }, grace: true });
  await jest.advanceTimersByTimeAsync(RECONNECT_GRACE_MS - 1);
  expect(machineConnection('a')?.grace).toBe(true);
  await jest.advanceTimersByTimeAsync(1);
  expect(machineConnection('a')?.grace).toBe(false);
  const dials = jest.mocked(globalThis.fetch).mock.calls.length;
  await jest.advanceTimersByTimeAsync(120_000);
  expect(jest.mocked(globalThis.fetch).mock.calls.length).toBeGreaterThan(dials);
  expect(machineConnection('a')).toMatchObject({ status: { kind: 'reconnecting' }, grace: false });
});

test('a dial is marked slow 2 s into its grace, never when it opens sooner, and not after the grace', async () => {
  setMachines([paired('a')]);
  await jest.advanceTimersByTimeAsync(CONNECTING_SHOWN_AFTER_MS - 1);
  expect(machineConnection('a')).toMatchObject({ grace: true, slow: false });
  await welcome('a');
  await jest.advanceTimersByTimeAsync(RECONNECT_GRACE_MS);
  expect(machineConnection('a')).toMatchObject({ status: { kind: 'open' }, grace: false, slow: false });
  globalThis.fetch = jest.fn(async () => { throw new Error('offline'); }) as unknown as typeof fetch;
  socketsOf('a').at(-1)!.drop();
  await jest.advanceTimersByTimeAsync(CONNECTING_SHOWN_AFTER_MS - 1);
  expect(machineConnection('a')).toMatchObject({ grace: true, slow: false });
  await jest.advanceTimersByTimeAsync(1);
  expect(machineConnection('a')).toMatchObject({ grace: true, slow: true });
  await jest.advanceTimersByTimeAsync(RECONNECT_GRACE_MS - CONNECTING_SHOWN_AFTER_MS);
  expect(machineConnection('a')).toMatchObject({ grace: false, slow: false });
});

// Defect: a connection that comes back within the grace still turns offline when the old timer fires.
test('a machine that opens within its grace never turns offline', async () => {
  setMachines([paired('a')]);
  expect(machineConnection('a')).toMatchObject({ status: { kind: 'connecting' }, grace: true });
  const a = await welcome('a');
  expect(machineConnection('a')?.grace).toBe(false);
  a.drop();
  await jest.advanceTimersByTimeAsync(300);
  await welcome('a');
  expect(machineConnection('a')).toMatchObject({ status: { kind: 'open' }, grace: false });
  const opened = machineConnection('a');
  await jest.advanceTimersByTimeAsync(RECONNECT_GRACE_MS);
  expect(machineConnection('a')).toBe(opened);
});

// Defects: an open connection back from a long background is probed for 10 s before it redials,
// a short trip away replaces a live socket (making in-flight commands uncertain), or a machine
// waiting out its backoff keeps waiting after the app returns.
test('back from the background, a long-idle or dropped connection redials at once under a new grace', async () => {
  setMachines([paired('a'), paired('b')]);
  const a = await welcome('a');
  const b = await welcome('b');
  const appState = jest.mocked(AppState.addEventListener).mock.calls.at(-1)![1] as (state: string) => void;
  appState('background');
  jest.setSystemTime(Date.now() + BACKGROUND_RECONNECT_MS - 1);
  appState('active');
  await flush();
  expect([socketsOf('a'), socketsOf('b')]).toEqual([[a], [b]]);
  globalThis.fetch = jest.fn(async () => { throw new Error('offline'); }) as unknown as typeof fetch;
  b.drop();
  await jest.advanceTimersByTimeAsync(250);
  lastSocket('b').refuse();
  await jest.advanceTimersByTimeAsync(RECONNECT_GRACE_MS - 250);
  expect(machineConnection('b')?.grace).toBe(false);
  const before = dials();
  appState('background');
  jest.setSystemTime(Date.now() + BACKGROUND_RECONNECT_MS);
  appState('active');
  expect(a.closed).toBe(true);
  expect(machineConnection('a')).toMatchObject({ status: { kind: 'reconnecting' }, grace: true });
  expect(machineConnection('b')).toMatchObject({ status: { kind: 'reconnecting' }, grace: true });
  await flush();
  expect(dials()).toBe(before + 2);
});

// Defect: each return to the foreground restarted the attempt count of a machine that stayed down,
// so through an outage of any length the banner read "Reconnecting · attempt 1". The return still
// redials at once, and the machine's feeds resume from their cursor once it is back, with no Retry.
test('a return to the foreground redials a machine that stayed down at once, keeps counting, and resumes its feeds when it is back', async () => {
  setMachines([paired('a')]);
  const a = await welcome('a');
  const events: string[] = [];
  host.subscribe('skills', {}, { snapshot: (_, cursor) => events.push(`snap ${cursor}`), event: (_, cursor) => events.push(`evt ${cursor}`) }, { env: 'a' });
  await flush();
  const sub = a.frames().find(frame => frame.t === 'sub' && frame.topic === 'skills')!;
  a.frame({ t: 'snap', id: sub.id, cursor: 'c1', data: { skills: [], truncated: false } });
  await flush();
  globalThis.fetch = jest.fn(async () => { throw new Error('offline'); }) as unknown as typeof fetch;
  a.drop();
  await jest.advanceTimersByTimeAsync(60_000);
  const attempt = () => { const status = machineConnection('a')!.status; return status.kind === 'reconnecting' ? status.attempt : undefined; };
  const before = attempt()!;
  expect(before).toBeGreaterThan(3);
  const appState = jest.mocked(AppState.addEventListener).mock.calls.at(-1)![1] as (state: string) => void;
  appState('background');
  jest.setSystemTime(Date.now() + 60 * 60_000);
  const held = jest.mocked(globalThis.fetch).mock.calls.length;
  appState('active');
  await flush();
  expect(jest.mocked(globalThis.fetch).mock.calls.length).toBe(held + 1);
  expect(attempt()).toBe(before + 1);
  globalThis.fetch = jest.fn(async () => ({ status: 200, json: async () => ({ ticket: 'ticket' }) })) as unknown as typeof fetch;
  await jest.advanceTimersByTimeAsync(250);
  const back = await welcome('a');
  expect(machineConnection('a')?.status.kind).toBe('open');
  const resumed = back.frames().find(frame => frame.t === 'sub' && frame.topic === 'skills')!;
  expect(resumed).toMatchObject({ cursor: 'c1', env: 'a' });
  back.frame({ t: 'evt', id: resumed.id, cursor: 'c2', data: { skills: [], truncated: false } });
  await flush();
  expect(events).toEqual(['snap c1', 'evt c2']);
});

// Review M1. Defect: a grace armed just before iOS suspends the app (a drop seen on the way to the
// background) keeps its old deadline, so the offline warning shows the moment the app returns.
test('a return from the background starts a fresh grace, even over one armed before it left', async () => {
  setMachines([paired('a')]);
  const a = await welcome('a');
  const appState = jest.mocked(AppState.addEventListener).mock.calls.at(-1)![1] as (state: string) => void;
  globalThis.fetch = jest.fn(async () => { throw new Error('offline'); }) as unknown as typeof fetch;
  appState('background');
  a.drop();
  await flush();
  expect(machineConnection('a')?.grace).toBe(true);
  await jest.advanceTimersByTimeAsync(RECONNECT_GRACE_MS - 1);
  appState('active');
  await flush();
  expect(machineConnection('a')).toMatchObject({ grace: true, slow: false });
  await jest.advanceTimersByTimeAsync(CONNECTING_SHOWN_AFTER_MS);
  expect(machineConnection('a')).toMatchObject({ grace: true, slow: true });
  await jest.advanceTimersByTimeAsync(RECONNECT_GRACE_MS - CONNECTING_SHOWN_AFTER_MS - 1);
  expect(machineConnection('a')?.grace).toBe(true);
  await jest.advanceTimersByTimeAsync(1);
  expect(machineConnection('a')).toMatchObject({ status: { kind: 'reconnecting' }, grace: false });
});

// Review M1, as on a device: the old deadline comes due while the app is away (on iOS, at resume,
// maybe before the return is reported). Defect: the warning flashes before the fresh grace starts.
test('a grace that comes due while the app is away stays on until the return starts a fresh one', async () => {
  setMachines([paired('a')]);
  const a = await welcome('a');
  const appState = jest.mocked(AppState.addEventListener).mock.calls.at(-1)![1] as (state: string) => void;
  globalThis.fetch = jest.fn(async () => { throw new Error('offline'); }) as unknown as typeof fetch;
  appState('background');
  a.drop();
  await jest.advanceTimersByTimeAsync(RECONNECT_GRACE_MS + 5_000);
  expect(machineConnection('a')?.grace).toBe(true);
  appState('active');
  await jest.advanceTimersByTimeAsync(RECONNECT_GRACE_MS - 1);
  expect(machineConnection('a')?.grace).toBe(true);
  await jest.advanceTimersByTimeAsync(1);
  expect(machineConnection('a')?.grace).toBe(false);
});

// Defect: Retry redials a machine whose grace ran out without a new grace, so the warning stays up
// while it dials; or Retry during a grace pushes its deadline past 10 s.
test('Retry gives an offline machine a new grace, and never extends a running one', async () => {
  setMachines([paired('a')]);
  globalThis.fetch = jest.fn(async () => { throw new Error('offline'); }) as unknown as typeof fetch;
  await jest.advanceTimersByTimeAsync(RECONNECT_GRACE_MS);
  expect(machineConnection('a')?.grace).toBe(false);
  reconnectMachine('a');
  expect(machineConnection('a')?.grace).toBe(true);
  await jest.advanceTimersByTimeAsync(RECONNECT_GRACE_MS / 2);
  reconnectMachine('a');
  await jest.advanceTimersByTimeAsync(RECONNECT_GRACE_MS / 2);
  expect(machineConnection('a')?.grace).toBe(false);
});

// Defect: the network hook reaches one connector only, so a machine stays down after the phone's
// network returns until its 60 s backoff runs out.
test('network return redials every dropped machine without waiting for the backoff', async () => {
  setMachines([paired('a'), paired('b')]);
  const a = await welcome('a');
  const b = await welcome('b');
  const network = jest.mocked(addNetworkStateListener).mock.calls.at(-1)![0] as (state: { isConnected?: boolean }) => void;
  network({ isConnected: false });
  a.drop(); b.drop();
  await jest.advanceTimersByTimeAsync(120_000);
  expect([socketsOf('a'), socketsOf('b')]).toEqual([[a], [b]]);
  network({ isConnected: true });
  await flush();
  expect([socketsOf('a').length, socketsOf('b').length]).toEqual([2, 2]);
});

const pings = (socket: Socket) => socket.frames().filter(frame => frame.method === 'backend.ping').length;

// Defect: an open socket that died while the app was away for less than 10 s, or during a glance
// at Control Center, was noticed only after 15 s of silence and a 10 s probe.
test('back from a short trip or a glance away, an open machine is probed at once with a 3 s deadline', async () => {
  setMachines([paired('a')]);
  const a = await welcome('a');
  const appState = jest.mocked(AppState.addEventListener).mock.calls.at(-1)![1] as (state: string) => void;
  appState('inactive');
  appState('active');
  expect(pings(a)).toBe(1);
  a.frame({ t: 'res', id: a.frames().at(-1)!.id, ok: {} });
  appState('background');
  jest.setSystemTime(Date.now() + BACKGROUND_RECONNECT_MS - 1);
  appState('active');
  expect(pings(a)).toBe(2);
  await jest.advanceTimersByTimeAsync(CONNECTING_SHOWN_AFTER_MS);
  expect(machineConnection('a')?.checking).toBe(true);
  await jest.advanceTimersByTimeAsync(QUICK_PROBE_MS - CONNECTING_SHOWN_AFTER_MS - 1);
  expect(machineConnection('a')?.status.kind).toBe('open');
  await jest.advanceTimersByTimeAsync(1);
  expect(machineConnection('a')).toMatchObject({ status: { kind: 'reconnecting' }, grace: true });
});

test('a replacement socket is ready to drain waiting messages immediately after a failed return probe', async () => {
  setMachines([paired('a')]);
  const first = await welcome('a');
  const appState = jest.mocked(AppState.addEventListener).mock.calls.at(-1)![1] as (state: string) => void;
  appState('background');
  appState('active');
  await jest.advanceTimersByTimeAsync(QUICK_PROBE_MS);
  expect(first.closed).toBe(true);
  reconnectMachine('a');
  const replacement = await welcome('a');
  expect(replacement).not.toBe(first);
  expect(machineConnection('a')?.status.kind).toBe('open');
  expect(machineProbing('a')).toBe(false);
});

test('an open machine reads as probing from the background through its return probe, until any answer', async () => {
  setMachines([paired('a')]);
  const a = await welcome('a');
  const heard: boolean[] = [];
  const stopListening = onMachineProbing('a', probing => heard.push(probing));
  const appState = jest.mocked(AppState.addEventListener).mock.calls.at(-1)![1] as (state: string) => void;
  expect(machineProbing('a')).toBe(false);
  appState('background');
  expect(machineProbing('a')).toBe(true);
  appState('active');
  expect(machineProbing('a')).toBe(true);
  a.frame({ t: 'res', id: a.frames().at(-1)!.id, ok: {} });
  expect(machineProbing('a')).toBe(false);
  expect(heard).toEqual([true, false]);
  stopListening();
});

// Defect: moving to another network keeps `isConnected` true, so a socket left on the old one was
// noticed only after 15 s of silence and a 10 s probe, and a new network of the same type (Wi-Fi to
// Wi-Fi, a VPN's route) was no change at all. A burst of changes sends one ping.
test('any network path change probes every open machine at once with a 3 s deadline', async () => {
  setMachines([paired('a'), paired('b')]);
  const a = await welcome('a');
  const b = await welcome('b');
  const network = jest.mocked(addNetworkStateListener).mock.calls.at(-1)![0] as (state: { isConnected?: boolean; type?: string }) => void;
  network({ isConnected: true, type: 'WIFI' });
  network({ isConnected: true, type: 'WIFI' });
  expect([pings(a), pings(b)]).toEqual([1, 1]);
  b.frame({ t: 'res', id: b.frames().at(-1)!.id, ok: {} });
  await jest.advanceTimersByTimeAsync(QUICK_PROBE_MS - 1);
  expect([machineConnection('a')?.status.kind, machineConnection('b')?.status.kind]).toEqual(['open', 'open']);
  await jest.advanceTimersByTimeAsync(1);
  expect([machineConnection('a')?.status.kind, machineConnection('b')?.status.kind]).toEqual(['reconnecting', 'open']);
});

// Defect: a dial that started on the old network (Wi-Fi to cellular) held the machine until its
// 12 s deadline, because the path change only probed open machines.
test('a network path change replaces a dial that started on the old network', async () => {
  setMachines([paired('a')]);
  await flush();
  const stale = lastSocket('a');
  await jest.advanceTimersByTimeAsync(2_000);
  const network = jest.mocked(addNetworkStateListener).mock.calls.at(-1)![0] as (state: { isConnected?: boolean; type?: string }) => void;
  network({ isConnected: true, type: 'CELLULAR' });
  await flush();
  expect(stale.closed).toBe(true);
  expect(socketsOf('a')).toHaveLength(2);
});

// Defect: iOS runs a suspended app's timers late on return, so a probe armed before the app left
// drops a healthy socket when its deadline comes due, before the return can probe it afresh.
test('a probe deadline that comes due while the app is in the background never drops a machine', async () => {
  setMachines([paired('a')]);
  const a = await welcome('a');
  const appState = jest.mocked(AppState.addEventListener).mock.calls.at(-1)![1] as (state: string) => void;
  await jest.advanceTimersByTimeAsync(10_000);
  expect(pings(a)).toBe(1);
  await jest.advanceTimersByTimeAsync(5_000);
  appState('background');
  await jest.advanceTimersByTimeAsync(2_000);
  expect(machineConnection('a')?.status.kind).toBe('open');
  appState('active');
  expect(pings(a)).toBe(2);
  a.frame({ t: 'res', id: a.frames().at(-1)!.id, ok: {} });
  await jest.advanceTimersByTimeAsync(QUICK_PROBE_MS);
  expect(machineConnection('a')?.status.kind).toBe('open');
  expect(socketsOf('a')).toEqual([a]);
});

const offline = { isConnected: false, type: 'NONE' } as Awaited<ReturnType<typeof getNetworkStateAsync>>;

// Defects: the launch read of the network seeds only its type, and an offline report before the
// saved machines load reaches no connector, so a machine dials into no network and then reads
// "Reconnecting · attempt 1" while nothing is tried.
test('a machine added while the device is offline waits for the network, and says so', async () => {
  closeHostRuntime();
  jest.mocked(getNetworkStateAsync).mockResolvedValueOnce(offline);
  startHostRuntime();
  await flush();
  setMachines([paired('a')]);
  await flush();
  expect(dials()).toBe(0);
  expect(machineConnection('a')?.network).toBe(false);
  const network = jest.mocked(addNetworkStateListener).mock.calls.at(-1)![0] as (state: { isConnected?: boolean }) => void;
  network({ isConnected: true });
  await flush();
  expect(dials()).toBe(1);
  expect(machineConnection('a')?.network).toBe(true);
});

// Defect: a stale offline reading (a change missed while the app was suspended) holds every dial
// back: neither the return to the foreground nor Retry reads the network again.
test('a slow network read started before Retry cannot replace its newer offline reading', async () => {
  closeHostRuntime();
  let finish!: (state: Awaited<ReturnType<typeof getNetworkStateAsync>>) => void;
  jest.mocked(getNetworkStateAsync).mockImplementationOnce(() => new Promise(resolve => { finish = resolve; })).mockResolvedValueOnce(offline);
  startHostRuntime();
  setMachines([paired('a')]);
  reconnectMachine('a');
  await flush();
  expect(machineConnection('a')?.network).toBe(false);
  finish({ ...offline, isConnected: true });
  await flush();
  expect(machineConnection('a')?.network).toBe(false);
});

test('the return to the foreground and Retry read the network again', async () => {
  setMachines([paired('a')]);
  const a = await welcome('a');
  const appState = jest.mocked(AppState.addEventListener).mock.calls.at(-1)![1] as (state: string) => void;
  const network = jest.mocked(addNetworkStateListener).mock.calls.at(-1)![0] as (state: { isConnected?: boolean }) => void;
  network({ isConnected: false });
  a.drop();
  await jest.advanceTimersByTimeAsync(120_000);
  const before = dials();
  expect(machineConnection('a')?.network).toBe(false);
  appState('active');
  await flush();
  expect(dials()).toBe(before + 1);
  await welcome('a');
  network({ isConnected: false });
  socketsOf('a').at(-1)!.drop();
  await flush();
  const held = dials();
  reconnectMachine('a');
  await flush();
  expect(dials()).toBe(held + 1);
});

// Defect: "last seen" is when the phone noticed the drop, so a machine silent for minutes reads
// "last seen just now".
test('last seen is the last frame from the machine, not the moment the drop was noticed', async () => {
  setMachines([paired('a')]);
  const a = await welcome('a');
  await jest.advanceTimersByTimeAsync(5_000);
  const heard = Date.now();
  a.frame({ t: 'res', id: 999_999, ok: {} });
  await jest.advanceTimersByTimeAsync(14_000);
  a.drop();
  expect(machineConnection('a')?.lastSeen).toBe(heard);
});

// Defect: a call without `env` reaches some machine (a default or the first peer), so a call site
// that forgot its machine silently reads or writes the wrong one instead of failing loudly.
test('an env-less call fails env_required', async () => {
  setMachines([paired('a')]);
  const a = await welcome('a');
  await expect(host.call('projects.list', {})).rejects.toMatchObject({ wire: { code: 'bad_request', reason: 'env_required' } });
  expect(a.frames().filter(frame => frame.t === 'req')).toEqual([]);
});

// Defect: a new pairing of a connected machine opens a second connector, or drops the first one's
// subscriptions and outbox, instead of redialing it with the new credential (mobile-app D37).
test('a new pairing of a connected machine redials its connector and keeps its subscriptions', async () => {
  setMachines([paired('a')]);
  const a = await welcome('a');
  const end = jest.fn();
  host.subscribe('skills', {}, { snapshot() {}, event() {}, end }, { env: 'a' });
  await flush();
  setMachines([paired('a'), { ...paired('a'), deviceId: 'phone-a2', deviceToken: 'token-2' }]);
  const replacement = await welcome('a');
  expect(a.closed).toBe(true);
  expect(socketsOf('a')).toHaveLength(2);
  expect(JSON.parse(replacement.sent[0]).client.id).toMatch(/^phone-a2:/);
  expect([replacement.protocols, replacement.headers]).toEqual([['minicode.1'], { Authorization: 'Bearer token-2' }]);
  expect(replacement.frames().some(frame => frame.t === 'sub' && frame.topic === 'skills')).toBe(true);
  expect(end).not.toHaveBeenCalled();
});

test.each(['re-pair', 'restart'] as const)('a delayed old ticket rejection cannot unpair the new credential after %s', async transition => {
  closeHostRuntime();
  const unpaired = jest.fn();
  startHostRuntime({ onUnpaired: unpaired });
  let rejectOld!: (response: { status: number; json: () => Promise<{ reason: string }> }) => void;
  const oldTicket = new Promise<{ status: number; json: () => Promise<{ reason: string }> }>(resolve => { rejectOld = resolve; });
  jest.mocked(globalThis.fetch).mockImplementationOnce(() => oldTicket as never);
  setMachines([paired('a')]);
  await flush();
  const oldDirect = lastSocket('a');
  expect(oldDirect.headers).toEqual({ Authorization: 'Bearer token' });
  oldDirect.refuse();
  await jest.advanceTimersByTimeAsync(250);
  expect(globalThis.fetch).toHaveBeenCalledTimes(1);
  expect(jest.mocked(globalThis.fetch).mock.calls[0][1]).toMatchObject({ headers: { Authorization: 'Bearer token' } });
  if (transition === 'restart') {
    closeHostRuntime();
    startHostRuntime({ onUnpaired: unpaired });
  }
  setMachines([{ ...paired('a'), deviceId: 'phone-a2', deviceToken: 'token-2' }]);
  const replacement = await welcome('a');
  if (transition === 're-pair') expect(jest.mocked(globalThis.fetch).mock.calls.at(-1)![1]).toMatchObject({ headers: { Authorization: 'Bearer token-2' } });
  else expect(replacement.headers).toEqual({ Authorization: 'Bearer token-2' });
  oldDirect.onerror?.();
  oldDirect.onclose?.({ code: 4401, reason: 'revoked' });
  rejectOld({ status: 401, json: async () => ({ reason: 'invalid_device_token' }) });
  await flush();
  expect(unpaired).not.toHaveBeenCalled();
  expect(machineConnection('a')?.status.kind).toBe('open');
  expect(replacement.closed).toBe(false);
  closeHostRuntime();
  expect(replacement.closed).toBe(true);
  await jest.advanceTimersByTimeAsync(RECONNECT_GRACE_MS);
  expect(machineConnection('a')).toBeUndefined();
  expect(socketsOf('a')).toEqual([oldDirect, replacement]);
});
