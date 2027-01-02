import type { SocketLike } from '@minicode/host/connector';
import { METHOD_ATTRS, PROTOCOL_GENERATION, TOPIC_ATTRS } from '@minicode/protocol';
import { createNativeConnections, QUICK_PROBE_MS, RESUME_REPLACE_AFTER_MS } from './connections';
import { createCredentialRepository, type SecureStorage } from './credentials';

const route = { host: 'atlas.local', port: 3784, certSha256: 'ab'.repeat(32) };
const moved = { ...route, host: '192.168.1.20', certSha256: 'cd'.repeat(32) };
const token = { deviceId: 'phone', deviceToken: 'synthetic-token' };
const paired = { ...token, environmentId: 'a', baseUrl: 'https://a.test', name: 'a' };
const WELCOME = { t: 'welcome', protocol: PROTOCOL_GENERATION, bootId: 'boot', environmentId: 'a', namespace: 'dev', build: 'b', methods: Object.keys(METHOD_ATTRS), topics: Object.keys(TOPIC_ATTRS), capabilities: ['device-upgrade-v1'] };
class TestSocket implements SocketLike {
  binaryType = 'arraybuffer' as const;
  readyState = 0;
  onopen: SocketLike['onopen'] = null;
  onmessage: SocketLike['onmessage'] = null;
  onclose: SocketLike['onclose'] = null;
  onerror: SocketLike['onerror'] = null;
  send() {}
  close() { this.readyState = 3; }
  drop(code: number) { this.readyState = 3; this.onclose?.({ code, reason: '' }); }
  welcome(extra: object = {}) { this.readyState = 1; this.onopen?.(); this.onmessage?.({ data: JSON.stringify({ ...WELCOME, ...extra }) }); }
}
function world() {
  const values = new Map<string, string>();
  const storage: SecureStorage = {
    getItemAsync: async key => values.get(key) ?? null,
    setItemAsync: async (key, value) => { values.set(key, value); },
    deleteItemAsync: async key => { values.delete(key); },
  };
  const credentials = createCredentialRepository({ namespace: 'minicode', storage, randomBytes: () => new Uint8Array(16) });
  const saved: TestSocket[] = [], local: { route: unknown; token: string; socket: TestSocket }[] = [];
  const onUnpaired = jest.fn();
  let appListener: (state: string) => void = () => {};
  const controller = createNativeConnections({
    credentials, identity: { read: () => ({ name: 'Synthetic phone' }) }, app: 'minicode', fetch: jest.fn(async () => ({ status: 200, json: async () => ({ ticket: 't' }) })), onUnpaired,
    appState: { currentState: 'active', addEventListener: (_event, listener) => { appListener = listener; return { remove() {} }; } }, network: { read: async () => ({ isConnected: true }), subscribe: () => ({ remove() {} }) },
    openSocket: () => { const socket = new TestSocket(); saved.push(socket); return socket; },
    openLan: (lan, deviceToken) => { const socket = new TestSocket(); local.push({ route: lan, token: deviceToken, socket }); return { url: 'wss://local/ws', socket }; },
  });
  return { controller, credentials, storage, saved, local, onUnpaired, setAppState: (state: string) => appListener(state) };
}
const settle = (ms = 0) => jest.advanceTimersByTimeAsync(ms);
beforeEach(() => { jest.useFakeTimers(); });
afterEach(() => { jest.useRealTimers(); });

test('a route learned over the saved origin is kept with the token and a cold start dials it first', async () => {
  const first = world();
  await first.credentials.saveToken('a', token);
  first.controller.setMachines([paired]); await settle();
  expect(first.local).toHaveLength(0);
  first.saved[0].welcome({ lan: route }); await settle();
  const read = await first.credentials.readToken('a');
  expect(read).toEqual({ ...token, lan: route });
  first.controller.dispose();
  const next = world();
  next.controller.setMachines([{ ...paired, ...read }]); await settle();
  expect(next.local).toMatchObject([{ route, token: 'synthetic-token' }]);
  next.local[0].socket.welcome(); await settle(QUICK_PROBE_MS);
  expect(next.controller.machines.status('a').kind).toBe('open');
  expect(next.saved).toHaveLength(0);
  next.controller.dispose();
});
test('a changed route replaces the old one, a welcome without one clears it, and a local welcome changes nothing', async () => {
  const f = world();
  await f.credentials.saveToken('a', token); await f.credentials.saveLan('a', token.deviceToken, route);
  f.controller.setMachines([{ ...paired, lan: route }]); await settle();
  f.local[0].socket.welcome({ lan: moved }); await settle();
  expect((await f.credentials.readToken('a'))?.lan).toEqual(route);
  f.controller.reconnect('a'); await settle(RESUME_REPLACE_AFTER_MS);
  f.saved[0].welcome({ lan: moved }); await settle();
  expect((await f.credentials.readToken('a'))?.lan).toEqual(moved);
  f.controller.reconnect('a'); await settle(RESUME_REPLACE_AFTER_MS);
  expect(f.local.at(-1)?.route).toEqual(moved);
  f.saved[1].welcome(); await settle();
  expect(await f.credentials.readToken('a')).toEqual(token);
  f.controller.reconnect('a'); await settle();
  expect(f.local).toHaveLength(3);
  f.controller.dispose();
});
test('a Mac that permits local access but is not listening keeps its route through the outage, a restart and the loss of the saved address', async () => {
  const permitted = { capabilities: ['device-upgrade-v1', 'lan-enabled-v1'] };
  const f = world();
  await f.credentials.saveToken('a', token); await f.credentials.saveLan('a', token.deviceToken, route);
  f.controller.setMachines([{ ...paired, lan: route }]); await settle(RESUME_REPLACE_AFTER_MS);
  const touched = [jest.spyOn(f.storage, 'setItemAsync'), jest.spyOn(f.storage, 'getItemAsync')];
  f.saved[0].welcome(permitted); await settle();
  for (const spy of touched) expect(spy).not.toHaveBeenCalled();
  f.saved[0].drop(1006); await settle(250);
  expect(f.local).toHaveLength(2);
  f.local[1].socket.welcome(); await settle();
  expect(f.controller.machines.status('a').kind).toBe('open');
  const read = await f.credentials.readToken('a');
  expect(read).toEqual({ ...token, lan: route });
  f.controller.dispose();
  const next = world();
  next.controller.setMachines([{ ...paired, ...read }]); await settle();
  next.local[0].socket.welcome(); await settle();
  expect(next.controller.machines.status('a').kind).toBe('open');
  expect(next.saved).toHaveLength(0);
  next.controller.dispose();
});
test.each(['User interaction is not allowed', 'I/O error synthetic-token atlas.local'])('a route the Keychain refuses (%s) is used at once, retried by the next welcome, then left alone while unchanged', async message => {
  const f = world(), logged = jest.spyOn(console, 'error').mockImplementation(() => {});
  await f.credentials.saveToken('a', token);
  const write = jest.spyOn(f.storage, 'setItemAsync').mockRejectedValueOnce(new Error(message)), read = jest.spyOn(f.storage, 'getItemAsync');
  f.controller.setMachines([paired]); await settle();
  f.saved[0].welcome({ lan: route }); await settle();
  expect(logged.mock.calls).toEqual(message.startsWith('User') ? [] : [['Local route not saved']]);
  expect(f.controller.machines.status('a').kind).toBe('open');
  for (let index = 1; index <= 2; index++) {
    f.controller.reconnect('a'); await settle(RESUME_REPLACE_AFTER_MS);
    expect(f.local).toHaveLength(index);
    f.saved[index].welcome({ lan: route }); await settle();
    expect([write.mock.calls.length, read.mock.calls.length]).toEqual([2, 2]);
  }
  expect((await f.credentials.readToken('a'))?.lan).toEqual(route);
  f.controller.dispose(); logged.mockRestore();
});
test('a local refusal keeps the pairing, its token and its route, and uses the saved origin', async () => {
  const f = world();
  await f.credentials.saveToken('a', token); await f.credentials.saveLan('a', token.deviceToken, route);
  f.controller.setMachines([{ ...paired, lan: route }]); await settle();
  f.local[0].socket.onopen?.(); f.local[0].socket.drop(4401); await settle();
  expect(f.onUnpaired).not.toHaveBeenCalled();
  expect(await f.credentials.readToken('a')).toEqual({ ...token, lan: route });
  f.saved[0].welcome({ lan: route }); await settle();
  expect(f.controller.machines.status('a').kind).toBe('open');
  f.controller.dispose();
});
test('a revocation on an accepted local link ends the pairing it dialed with, and its route goes with the token', async () => {
  const f = world();
  await f.credentials.saveToken('a', token); await f.credentials.saveLan('a', token.deviceToken, route);
  f.controller.setMachines([{ ...paired, lan: route }]); await settle();
  f.local[0].socket.welcome(); await settle();
  f.local[0].socket.drop(4401); await settle();
  expect(f.onUnpaired).toHaveBeenCalledWith('a', true, 'synthetic-token');
  expect(await f.credentials.deleteIfCurrent('a', 'synthetic-token')).toBe(true);
  await f.credentials.saveLan('a', 'synthetic-token', route);
  expect(await f.credentials.readToken('a')).toBeUndefined();
  f.controller.dispose();
});
test('a new pairing starts without the old route and a late one for the old token is refused', async () => {
  const f = world();
  await f.credentials.saveToken('a', token); await f.credentials.saveLan('a', token.deviceToken, route);
  f.controller.setMachines([{ ...paired, lan: route }]); await settle();
  await f.credentials.saveToken('a', { ...token, deviceToken: 'new-token' });
  f.controller.setMachines([{ ...paired, deviceToken: 'new-token' }]); await settle();
  await f.credentials.saveLan('a', 'synthetic-token', route);
  expect(await f.credentials.readToken('a')).toEqual({ ...token, deviceToken: 'new-token' });
  expect(f.local).toHaveLength(1);
  expect(f.saved).toHaveLength(1);
  f.controller.dispose();
});
test('a malformed saved route is ignored and its token still loads', async () => {
  const f = world();
  await f.credentials.saveToken('a', token); await f.credentials.saveLan('a', token.deviceToken, { ...route, host: 'evil.example.com' });
  expect(await f.credentials.readToken('a')).toEqual(token);
  f.controller.dispose();
});
test('a return after a long time away tries the local route first', async () => {
  const f = world();
  f.controller.setMachines([{ ...paired, lan: route }]); await settle();
  f.local[0].socket.drop(1006); await settle();
  f.saved[0].welcome({ lan: route }); await settle();
  f.setAppState('background'); await settle(61_000);
  f.setAppState('active'); await settle();
  expect(f.local).toHaveLength(2);
  f.local[1].socket.welcome(); await settle();
  expect(f.controller.machines.status('a').kind).toBe('open');
  expect(f.saved).toHaveLength(1);
  f.controller.dispose();
});
