import type { HostStatus } from '@minicode/host';
import type { Connector, SocketLike } from '@minicode/host/connector';
import type { FetchLike } from '@minicode/host/pairing';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { cachedSubscribe, createClient, valueKey, withValueCache, type SavedLists, type SavedValue, type ValueCache } from '@minicode/client';
import { METHOD_ATTRS, PROTOCOL_GENERATION, TOPIC_ATTRS, type HostSessionSummary, type Welcome } from '@minicode/protocol';
import { BACKGROUND_RECONNECT_MS, createNativeConnections, QUICK_PROBE_MS, RESUME_REPLACE_AFTER_MS } from './connections';
import { createCredentialRepository, type SecureStorage } from './credentials';

const credential = (environmentId: string) => ({ environmentId, baseUrl: `https://${environmentId}.test`, name: environmentId, deviceId: `phone-${environmentId}`, deviceToken: `synthetic-${environmentId}` });
function fixture() {
  const appRemove = jest.fn(), networkRemove = jest.fn(), adopt = jest.fn();
  const statusCallbacks: ((status: HostStatus) => void)[] = [];
  const connectors: Connector[] = [];
  const storage: SecureStorage = { getItemAsync: async () => null, setItemAsync: async () => {}, deleteItemAsync: async () => {} };
  let appStateNow = 'active', appListener: ((state: string) => void) | undefined;
  const setAppState = (state: string) => { appStateNow = state; appListener?.(state); };
  const controller = createNativeConnections({
    credentials: createCredentialRepository({ namespace: 'minibot', storage, randomBytes: () => new Uint8Array(16) }),
    identity: { read: () => ({ name: 'Synthetic phone' }), adopt },
    appState: { get currentState() { return appStateNow; }, addEventListener: (_event, listener) => { appListener = listener; return { remove: appRemove }; } }, network: { read: async () => ({ isConnected: true }), subscribe: () => ({ remove: networkRemove }) },
    fetch: jest.fn(), openSocket: jest.fn(),
    connect(record) {
      const scheduler = createManualScheduler(), host = createMockHost({ scenario: 'empty', environmentId: record.environmentId, scheduler }); scheduler.advance(0);
      const connector: Connector = Object.assign(Object.create(host), {
        onStatus(fn: (status: HostStatus) => void) { statusCallbacks.push(fn); return jest.fn(); },
        reconnect: jest.fn(), wake: jest.fn(), suspend: jest.fn(), lastHeard: () => undefined,
        setOnline: jest.fn(), close: jest.fn(), uncertainCommands: () => [], adoptUncertain() {}, discard() {},
      });
      connectors.push(connector); return connector;
    },
  });
  return { controller, connectors, appRemove, networkRemove, statusCallbacks, adopt, setAppState };
}
test('adding a second pairing keeps the first connector and requires an explicit machine for calls', async () => {
  const f = fixture();
  try {
    f.controller.setMachines([credential('a')]);
    const first = f.connectors[0];
    f.controller.setMachines([credential('a'), credential('b')]);
    expect(f.connectors).toHaveLength(2); expect(first.close).not.toHaveBeenCalled();
    await expect(f.controller.host.call('projects.list', {})).rejects.toMatchObject({ wire: { reason: 'env_required' } });
    expect(await f.controller.host.call('projects.list', {}, { env: 'b' })).toEqual([]);
    expect(f.controller.machines.status('a').kind).toBe('open');
  } finally { f.controller.dispose(); }
});
test('disposal releases every platform listener and ignores a late old-connector identity update', () => {
  const f = fixture(); f.controller.setMachines([credential('a')]);
  const original = f.connectors[0].status;
  if (original.kind !== 'open') throw new Error('Fixture did not open');
  const notify = jest.fn(); f.controller.subscribeConnections(notify);
  f.controller.dispose(); notify.mockClear();
  f.statusCallbacks[0]({ ...original, welcome: { ...original.welcome, device: { name: 'Late old identity', updatedAt: 10 } } });
  expect(f.adopt).not.toHaveBeenCalled(); expect(notify).not.toHaveBeenCalled();
  expect(f.appRemove).toHaveBeenCalledTimes(1); expect(f.networkRemove).toHaveBeenCalledTimes(1); expect(f.connectors[0].close).toHaveBeenCalledTimes(1);
});

// Plan R4. Defects: a refresh push in the background never redials the frozen sockets, or its end
// leaves them dialing while iOS suspends the app.
test('a background wake redials the suspended machines and its release suspends them again', () => {
  const f = fixture();
  try {
    f.controller.setMachines([credential('a')]);
    const connector = f.connectors[0];
    f.setAppState('background');
    expect(connector.suspend).toHaveBeenCalledTimes(1);
    const wake = f.controller.wakeInBackground();
    expect(wake.woke).toBe(true);
    expect(connector.reconnect).toHaveBeenCalledTimes(1);
    wake.release(); wake.release();
    expect(connector.suspend).toHaveBeenCalledTimes(2);
  } finally { f.controller.dispose(); }
});
// Plan R4. Defect: the owner opens the app while a background run is still waiting, and its release
// suspends the connections of the app on screen.
test('a release after the app came back leaves its connections running', () => {
  const f = fixture();
  try {
    f.controller.setMachines([credential('a')]);
    const connector = f.connectors[0];
    f.setAppState('background');
    const wake = f.controller.wakeInBackground();
    f.setAppState('active');
    wake.release();
    expect(connector.suspend).toHaveBeenCalledTimes(1);
  } finally { f.controller.dispose(); }
});
// Plan R4. Defect: a refresh push that lands while the app is open replaces its live sockets.
test('a pairing loaded after backgrounding suspends its connector until return', () => {
  const f = fixture();
  try {
    f.setAppState('background');
    f.controller.setMachines([credential('late')]);
    expect(f.connectors[0].suspend).toHaveBeenCalledTimes(1);
    f.setAppState('active');
    expect(f.connectors[0].wake).toHaveBeenCalled();
  } finally { f.controller.dispose(); }
});

test('a wake in the foreground touches nothing', () => {
  const f = fixture();
  try {
    f.controller.setMachines([credential('a')]);
    const connector = f.connectors[0];
    const wake = f.controller.wakeInBackground();
    wake.release();
    expect(wake.woke).toBe(false);
    expect(connector.reconnect).not.toHaveBeenCalled();
    expect(connector.suspend).not.toHaveBeenCalled();
  } finally { f.controller.dispose(); }
});
test('a paired machine dials with its current device token first, then a ticket, and an unpaired ending names the token dialed', async () => {
  jest.useFakeTimers();
  const storage: SecureStorage = { getItemAsync: async () => null, setItemAsync: async () => {}, deleteItemAsync: async () => {} };
  const opened: { url: string; protocols: string[]; headers?: Record<string, string>; socket: SocketLike }[] = [];
  const fetch = jest.fn<ReturnType<FetchLike>, Parameters<FetchLike>>(async () => ({ status: 401, json: async () => ({ reason: 'invalid_device_token' }) }));
  const onUnpaired = jest.fn();
  const controller = createNativeConnections({
    credentials: createCredentialRepository({ namespace: 'minicode', storage, randomBytes: () => new Uint8Array(16) }),
    identity: { read: () => ({ name: 'Synthetic phone' }) }, app: 'minicode', onUnpaired, fetch,
    appState: { currentState: 'active', addEventListener: () => ({ remove() {} }) }, network: { read: async () => ({ isConnected: true }), subscribe: () => ({ remove() {} }) },
    openSocket: (url, protocols, headers) => {
      const socket: SocketLike = { binaryType: 'arraybuffer', readyState: 0, send() {}, close() {}, onopen: null, onmessage: null, onclose: null, onerror: null };
      opened.push({ url, protocols, ...(headers === undefined ? {} : { headers }), socket }); return socket;
    },
  });
  try {
    controller.setMachines([credential('a')]);
    controller.setMachines([{ ...credential('a'), deviceToken: 'synthetic-a-repaired' }]);
    expect(opened.map(({ url, protocols, headers }) => ({ url, protocols, headers }))).toEqual([
      { url: 'wss://a.test/ws', protocols: ['minicode.1'], headers: { Authorization: 'Bearer synthetic-a' } },
      { url: 'wss://a.test/ws', protocols: ['minicode.1'], headers: { Authorization: 'Bearer synthetic-a-repaired' } },
    ]);
    expect(fetch).not.toHaveBeenCalled();
    opened[1].socket.onerror?.();
    await jest.advanceTimersByTimeAsync(250);
    expect(fetch).toHaveBeenCalledTimes(1);
    expect(fetch.mock.calls[0][0]).toBe('https://a.test/auth/ticket');
    expect(fetch.mock.calls[0][1].headers).toEqual({ Authorization: 'Bearer synthetic-a-repaired' });
    expect(controller.machines.status('a')).toMatchObject({ kind: 'failed', reason: 'unpaired' });
    expect(onUnpaired).toHaveBeenCalledWith('a', false, 'synthetic-a-repaired');
  } finally { controller.dispose(); jest.useRealTimers(); }
});

class TestSocket implements SocketLike {
  binaryType = 'arraybuffer' as const;
  readyState = 0;
  onopen: SocketLike['onopen'] = null;
  onmessage: SocketLike['onmessage'] = null;
  onclose: SocketLike['onclose'] = null;
  onerror: SocketLike['onerror'] = null;
  sent: Record<string, unknown>[] = [];
  send(data: string | ArrayBuffer) { if (typeof data === 'string') this.sent.push(JSON.parse(data) as Record<string, unknown>); }
  close() { this.readyState = 3; this.onclose?.({ code: 1000, reason: 'closed' }); }
  frame(frame: unknown) { this.onmessage?.({ data: JSON.stringify(frame) }); }
  subs() { return this.sent.filter(frame => frame.t === 'sub'); }
}
const WELCOME: Welcome = { protocol: PROTOCOL_GENERATION, bootId: 'boot', environmentId: 'a', namespace: 'dev', build: 'build-1', methods: Object.keys(METHOD_ATTRS), topics: Object.keys(TOPIC_ATTRS), capabilities: [] };
function nativeWorld(welcome: Welcome = WELCOME) {
  const sockets: TestSocket[] = [];
  const storage: SecureStorage = { getItemAsync: async () => null, setItemAsync: async () => {}, deleteItemAsync: async () => {} };
  const controller = createNativeConnections({
    credentials: createCredentialRepository({ namespace: 'minicode', storage, randomBytes: () => new Uint8Array(16) }),
    identity: { read: () => ({ name: 'Synthetic phone' }) }, app: 'minicode', fetch: jest.fn(),
    appState: { currentState: 'active', addEventListener: () => ({ remove() {} }) }, network: { read: async () => ({ isConnected: true }), subscribe: () => ({ remove() {} }) },
    openSocket: () => { const socket = new TestSocket(); sockets.push(socket); return socket; },
  });
  const client = createClient({ host: controller.host, machines: controller.machines, cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} }, notify: run => { run(); return () => {}; } });
  async function connect() {
    await jest.advanceTimersByTimeAsync(0);
    const socket = sockets.at(-1)!;
    socket.readyState = 1; socket.onopen?.();
    socket.frame({ t: 'welcome', ...welcome });
    await jest.advanceTimersByTimeAsync(0);
    return socket;
  }
  async function answer(socket: TestSocket, topic: string, data: unknown, cursor = `${topic}-1`) {
    const sub = socket.subs().findLast(frame => frame.topic === topic)!;
    socket.frame({ t: 'snap', id: sub.id, cursor, data });
    await jest.advanceTimersByTimeAsync(0);
  }
  async function reconnect(socket: TestSocket) {
    socket.readyState = 3; socket.onclose?.({ code: 1006, reason: 'dropped' });
    await jest.advanceTimersByTimeAsync(1_000);
    return connect();
  }
  return { controller, client, connect, answer, reconnect, dispose() { client.dispose(); controller.dispose(); } };
}

test('after a reconnect the open conversation and the lists are requested before the other retained subscriptions', async () => {
  jest.useFakeTimers();
  const world = nativeWorld();
  try {
    world.controller.setMachines([credential('a')]);
    const socket = await world.connect();
    const quiet = { snapshot() {}, event() {} };
    for (let index = 0; index < 8; index++) world.controller.machines.subscribe(index % 2 ? 'settings' : 'machines', {}, quiet, 'a');
    world.client.sessions.acquire({ environmentId: 'a', sessionId: 'on-screen' }, { view: 'chat', retention: 'opened' });
    world.client.indexes.acquire('a');
    await world.answer(socket, 'projects', [{ id: 'p', name: 'p', cwd: '/p' }]);
    for (let index = 0; index < 8; index++) world.controller.machines.subscribe(index % 2 ? 'monitor.stats' : 'backend.status', {}, quiet, 'a');
    const first = ['session', 'projects', 'sessions.list', 'pins'];
    expect(socket.subs().filter(frame => frame.topic !== 'client.requests')).toHaveLength(20);
    const replacement = await world.reconnect(socket);
    expect(replacement.subs().slice(0, first.length).map(frame => frame.topic)).toEqual(first);
    expect(replacement.subs().filter(frame => frame.topic !== 'client.requests')).toHaveLength(20);
  } finally { world.dispose(); jest.useRealTimers(); }
});

test('a reconnect offers the digest of each cached value and names every list row held, live-event rows included', async () => {
  jest.useFakeTimers();
  const world = nativeWorld({ ...WELCOME, capabilities: ['value-unchanged-v1'] });
  const values = new Map<string, SavedValue<unknown>>();
  const valueCache: ValueCache = { read: <T>(_env: string, key: string) => values.get(key) as SavedValue<T> | undefined, write(_env, key, value) { values.set(key, value); }, forget() {}, retainProjects() {} };
  const machines = withValueCache(world.controller.machines, (method, params, options) => world.controller.host.read(method, params, options), valueCache);
  const lists: { held?: SavedLists } = {};
  const client = createClient({ host: world.controller.host, machines, cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} }, valueCache,
    listCache: { read: () => lists.held, write(_env, saved) { lists.held = saved; }, forget() {} }, notify: run => { run(); return () => {}; } });
  const row = (id: string): HostSessionSummary => ({ id, projectId: 'p', revision: 1, status: 'idle', createdAt: 1, updatedAt: 1, title: id, cwd: '/p', harness: 'claude', model: 'm', runtimeMode: 'supervised' });
  try {
    world.controller.setMachines([credential('a')]);
    const socket = await world.connect();
    cachedSubscribe(machines)('settings', {}, { saved() {}, snapshot() {}, event() {} }, 'a');
    client.indexes.acquire('a');
    expect(socket.subs().find(frame => frame.topic === 'settings')).toMatchObject({ have: '' });
    await world.answer(socket, 'projects', [{ id: 'p', name: 'p', cwd: '/p' }]);
    await world.answer(socket, 'sessions.list', [row('one')]);
    const settings = socket.subs().find(frame => frame.topic === 'settings')!;
    socket.frame({ t: 'snap', id: settings.id, cursor: 's1', data: { synthetic: true }, digest: 'settings-digest' });
    const list = socket.subs().find(frame => frame.topic === 'sessions.list')!;
    socket.frame({ t: 'evt', id: list.id, cursor: 'l2', data: { kind: 'upsert', session: row('live') } });
    await jest.advanceTimersByTimeAsync(0);
    expect(values.get(valueKey('settings', {}))).toMatchObject({ digest: 'settings-digest' });
    const replacement = await world.reconnect(socket);
    const resumed = replacement.subs().filter(frame => frame.topic === 'settings');
    expect(resumed).toMatchObject([{ have: 'settings-digest' }]);
    replacement.frame({ t: 'snap', id: resumed[0]!.id, cursor: 's2', data: null, digest: 'settings-digest', unchanged: true });
    await jest.advanceTimersByTimeAsync(0);
    expect(replacement.subs().filter(frame => frame.topic === 'settings')).toHaveLength(1);
    expect(values.get(valueKey('settings', {}))).toMatchObject({ value: { synthetic: true }, digest: 'settings-digest' });
    expect(replacement.subs().find(frame => frame.topic === 'sessions.list')!.params).toEqual({ projectId: 'p', acceptUnchanged: true, known: [{ id: 'one', revision: 1 }, { id: 'live', revision: 1 }] });
  } finally { client.dispose(); world.dispose(); jest.useRealTimers(); }
});

const listRow = (id: string): HostSessionSummary => ({ id, projectId: 'p', revision: 1, status: 'idle', createdAt: 1, updatedAt: 1, title: id, cwd: '/p', harness: 'claude', model: 'm', runtimeMode: 'supervised' });
test('a session list waiting for its machine reports no failure and resumes when the machine answers (Defect: a list opened before the token loads, across a reconnect or across Disconnect and Connect reports environment_offline as a failure)', async () => {
  jest.useFakeTimers();
  const world = nativeWorld();
  try {
    const lease = world.client.projects.acquire('a', 'p');
    await jest.advanceTimersByTimeAsync(0);
    expect(lease.getSnapshot()).toEqual({ rows: [], fresh: false });
    world.controller.setMachines([credential('a')]);
    const socket = await world.connect();
    await world.answer(socket, 'sessions.list', [listRow('one')]);
    expect(lease.getSnapshot()).toMatchObject({ rows: [{ id: 'one' }], fresh: true });
    expect(lease.getSnapshot().error).toBeUndefined();
    const replacement = await world.reconnect(socket);
    expect(lease.getSnapshot().error).toBeUndefined();
    await world.answer(replacement, 'sessions.list', [listRow('one')], 'sessions.list-2');
    world.controller.setMachines([]);
    await jest.advanceTimersByTimeAsync(0);
    expect(lease.getSnapshot()).toMatchObject({ rows: [{ id: 'one' }], fresh: false });
    expect(lease.getSnapshot().error).toBeUndefined();
    world.controller.setMachines([credential('a')]);
    const again = await world.connect();
    await world.answer(again, 'sessions.list', [listRow('one'), listRow('two')], 'sessions.list-3');
    expect(lease.getSnapshot()).toMatchObject({ rows: [{ id: 'one' }, { id: 'two' }], fresh: true });
    expect(lease.getSnapshot().error).toBeUndefined();
  } finally { world.dispose(); jest.useRealTimers(); }
});
test('a list the machine ends reports its failure by kind, and acquiring it again resubscribes (Defects: an ended list reads as fine, carries the raw code as its words, or stays ended on Retry)', async () => {
  jest.useFakeTimers();
  const world = nativeWorld();
  try {
    world.controller.setMachines([credential('a')]);
    const socket = await world.connect();
    const lease = world.client.projects.acquire('a', 'p');
    await world.answer(socket, 'sessions.list', [listRow('one')]);
    const list = socket.subs().findLast(frame => frame.topic === 'sessions.list')!;
    socket.frame({ t: 'end', id: list.id, reason: 'failed' });
    await jest.advanceTimersByTimeAsync(0);
    expect(lease.getSnapshot()).toMatchObject({ rows: [{ id: 'one' }], fresh: false, error: { list: 'sessions', reason: 'failed' } });
    world.client.projects.acquire('a', 'p').release();
    expect(socket.subs().filter(frame => frame.topic === 'sessions.list')).toHaveLength(2);
    await world.answer(socket, 'sessions.list', [listRow('one')], 'sessions.list-2');
    expect(lease.getSnapshot()).toMatchObject({ rows: [{ id: 'one' }], fresh: true });
    expect(lease.getSnapshot().error).toBeUndefined();
  } finally { world.dispose(); jest.useRealTimers(); }
});

test('a background refresh keeps the socket its slow dial opened when the VPN reports a path change before the welcome', async () => {
  jest.useFakeTimers();
  const sockets: TestSocket[] = [];
  let appListener: ((state: string) => void) | undefined;
  let networkListener: ((state: { isConnected?: boolean }) => void) | undefined;
  const storage: SecureStorage = { getItemAsync: async () => null, setItemAsync: async () => {}, deleteItemAsync: async () => {} };
  const controller = createNativeConnections({
    credentials: createCredentialRepository({ namespace: 'minicode', storage, randomBytes: () => new Uint8Array(16) }),
    identity: { read: () => ({ name: 'Synthetic phone' }) }, app: 'minicode', fetch: jest.fn(),
    appState: { currentState: 'background', addEventListener: (_event, listener) => { appListener = listener; return { remove() {} }; } },
    network: { read: async () => ({ isConnected: true }), subscribe: listener => { networkListener = listener; return { remove() {} }; } },
    openSocket: () => { const socket = new TestSocket(); sockets.push(socket); return socket; },
  });
  try {
    appListener?.('background');
    controller.setMachines([credential('a')]);
    const wake = controller.wakeInBackground();
    await jest.advanceTimersByTimeAsync(2_900);
    const dialed = sockets.length;
    const socket = sockets.at(-1)!;
    socket.readyState = 1; socket.onopen?.();
    networkListener?.({ isConnected: true });
    await jest.advanceTimersByTimeAsync(0);
    expect(socket.readyState).toBe(1);
    expect(sockets).toHaveLength(dialed);
    socket.frame({ t: 'welcome', ...WELCOME });
    expect(controller.machines.status('a').kind).toBe('open');
    wake.release();
  } finally { controller.dispose(); jest.useRealTimers(); }
});

test('foreground return races a replacement at 150 ms while keeping a responsive socket intact', async () => {
  jest.useFakeTimers();
  const sockets: TestSocket[] = [];
  let appListener: ((state: string) => void) | undefined;
  const storage: SecureStorage = { getItemAsync: async () => null, setItemAsync: async () => {}, deleteItemAsync: async () => {} };
  const controller = createNativeConnections({
    credentials: createCredentialRepository({ namespace: 'minicode', storage, randomBytes: () => new Uint8Array(16) }),
    identity: { read: () => ({ name: 'Synthetic phone' }) }, app: 'minicode', fetch: jest.fn(),
    appState: { currentState: 'active', addEventListener: (_event, listener) => { appListener = listener; return { remove() {} }; } },
    network: { read: async () => ({ isConnected: true }), subscribe: () => ({ remove() {} }) },
    openSocket: () => { const socket = new TestSocket(); sockets.push(socket); return socket; },
  });
  try {
    controller.setMachines([credential('a')]);
    await jest.advanceTimersByTimeAsync(0);
    const first = sockets[0]!;
    first.readyState = 1; first.onopen?.();
    first.frame({ t: 'welcome', ...WELCOME });
    await jest.advanceTimersByTimeAsync(0);

    appListener?.('background');
    jest.setSystemTime(Date.now() + 5_000);
    appListener?.('active');
    const ping = first.sent.findLast(frame => frame.method === 'backend.ping')!;
    first.frame({ t: 'res', id: ping.id, ok: {} });
    await jest.advanceTimersByTimeAsync(RESUME_REPLACE_AFTER_MS * 2);
    expect(sockets).toHaveLength(1);
    expect(controller.machines.status('a').kind).toBe('open');

    appListener?.('background');
    jest.setSystemTime(Date.now() + 20_000);
    appListener?.('active');
    await jest.advanceTimersByTimeAsync(RESUME_REPLACE_AFTER_MS);
    expect(sockets).toHaveLength(2);
    const replacement = sockets[1]!;
    replacement.readyState = 1; replacement.onopen?.();
    replacement.frame({ t: 'welcome', ...WELCOME, bootId: 'boot-2' });
    await jest.advanceTimersByTimeAsync(0);
    expect(first.readyState).toBe(3);
    expect(controller.machines.status('a')).toMatchObject({ kind: 'open', welcome: { bootId: 'boot-2' } });
    expect(controller.machines.probing?.('a')).toBe(false);

    appListener?.('background');
    jest.setSystemTime(Date.now() + BACKGROUND_RECONNECT_MS);
    appListener?.('active');
    await jest.advanceTimersByTimeAsync(0);
    expect(replacement.readyState).toBe(3);
    expect(controller.machines.status('a').kind).toBe('reconnecting');
    expect(QUICK_PROBE_MS).toBe(3_000);
  } finally { controller.dispose(); jest.useRealTimers(); }
});
