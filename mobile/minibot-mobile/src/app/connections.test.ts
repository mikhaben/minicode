import type { Connector } from '@minicode/host/connector';
import type { HostStatus } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { FetchLike, PairedHost } from '@minicode/host/pairing';
import type { SecureStorage } from '@minicode/platform-native';
import { createMinibotPreferences, type PreferenceFiles } from './preferences';
import { createMinibotConnections } from './connections';

const paired = (id: string, token = `synthetic-${id}`): PairedHost => ({ environmentId: id, baseUrl: `https://${id}.test`, name: id, deviceId: `phone-${id}`, deviceToken: token });
type Seed = (stores: { values: Map<string, string>; files: PreferenceFiles; storage: SecureStorage }) => void;
function fixture(seed: Seed = () => {}) {
  const values = new Map<string, string>(), documents = new Map<string, string>();
  const storage: SecureStorage = {
    getItemAsync: jest.fn(async key => values.get(key) ?? null),
    setItemAsync: jest.fn(async (key, value) => { values.set(key, value); }), deleteItemAsync: jest.fn(async key => { values.delete(key); }),
  };
  const files = { read: jest.fn((name: string) => documents.get(name) ?? null), write: jest.fn((name: string, text: string) => { documents.set(name, text); }) };
  seed({ values, files, storage });
  const preferences = createMinibotPreferences({ files, secureStorage: storage, randomBytes: () => new Uint8Array(16).fill(1) });
  const connectors: (Connector & { emit(status: HostStatus): void })[] = [], clients: { app: string }[] = [];
  const appStates = new Set<(state: string) => void>();
  let fetch: FetchLike = jest.fn(async () => ({ status: 200, json: async () => ({ environmentId: 'a', deviceId: 'new-phone', deviceToken: 'new-token' }) }));
  const controller = createMinibotConnections({ preferences, fetch: (url, init) => fetch(url, init), openSocket: jest.fn(),
    appState: { currentState: 'active', addEventListener: (_event, listener) => { appStates.add(listener); return { remove() { appStates.delete(listener); } }; } }, network: { read: async () => ({ isConnected: true }), subscribe: () => ({ remove() {} }) },
    connect(record, client) {
      clients.push(client);
      const scheduler = createManualScheduler(), source = createMockHost({ scenario: 'empty', environmentId: record.environmentId, scheduler }); scheduler.advance(0);
      const listeners = new Set<(status: HostStatus) => void>();
      const connector: Connector & { emit(status: HostStatus): void } = Object.assign(Object.create(source), {
        onStatus(fn: (status: HostStatus) => void) { listeners.add(fn); return () => { listeners.delete(fn); }; },
        reconnect: jest.fn(), wake() {}, suspend() {}, setOnline() {}, close: jest.fn(), lastHeard: () => undefined,
        uncertainCommands: () => [], adoptUncertain() {}, discard() {}, emit(status: HostStatus) { for (const listener of [...listeners]) listener(status); },
      });
      connectors.push(connector); return connector;
    },
  });
  return { controller, preferences, connectors, clients, values, documents, storage, files, fetch: (next: FetchLike) => { fetch = next; },
    activate: () => { for (const listener of [...appStates]) listener('active'); } };
}
beforeEach(() => jest.useFakeTimers());
afterEach(() => jest.useRealTimers());
test('MiniBot stores its own identity and metadata, never reads Minicode files, and keeps the first machine when pairing a second', async () => {
  const f = fixture();
  f.values.set('minicode.deviceKey.v1', 'minicode-device');
  try {
    await f.controller.ready;
    expect(await f.preferences.credentials.deviceKey()).not.toBe('minicode-device');
    await f.controller.savePairing(paired('a')); const first = f.connectors[0];
    await f.controller.savePairing(paired('b'));
    expect(f.connectors).toHaveLength(2); expect(first.close).not.toHaveBeenCalled();
    expect(f.files.read.mock.calls.every(([name]) => name.startsWith('minibot-preferences-'))).toBe(true);
    expect([...f.documents.values()].join('')).not.toMatch(/deviceToken|synthetic-a|synthetic-b/);
    expect(JSON.stringify(f.controller.getSnapshot())).not.toMatch(/deviceToken|synthetic-a|synthetic-b/);
    expect(f.preferences.getSnapshot().value.device.name).toBe('Mini iPhone');
  } finally { f.controller.dispose(); }
});
test.each(['token', 'metadata'])('a refused %s save is visible before any connector is published and can retry its captured pairing', async failure => {
  const f = fixture();
  try {
    await f.controller.ready;
    if (failure === 'token') jest.mocked(f.storage.setItemAsync).mockRejectedValueOnce(new Error('Locked synthetic-a'));
    else f.files.write.mockImplementationOnce(() => { throw new Error('Disk full'); });
    await expect(f.controller.savePairing(paired('a'))).rejects.toThrow();
    expect(f.connectors).toHaveLength(0); expect(f.controller.getSnapshot().machines).toEqual([]);
    expect(f.controller.getSnapshot().error).toBeTruthy(); expect(f.controller.getSnapshot().error).not.toContain('synthetic-a');
    expect(f.controller.getSnapshot().unsaved).toBe(true);
    await f.controller.retryPairing();
    expect(f.connectors).toHaveLength(1); expect(f.controller.getSnapshot().error).toBeUndefined();
    expect(await f.preferences.credentials.readToken('a')).toEqual({ deviceId: 'phone-a', deviceToken: 'synthetic-a' });
  } finally { f.controller.dispose(); }
});
test('an old unpaired ending during this phone\'s replacement pairing cannot delete the new token', async () => {
  const f = fixture();
  try {
    await f.controller.ready; await f.controller.savePairing(paired('a', 'old-token'));
    let answer!: () => void, began!: () => void;
    const started = new Promise<void>(resolve => { began = resolve; });
    f.fetch(async () => { began(); await new Promise<void>(resolve => { answer = resolve; }); return { status: 200, json: async () => ({ environmentId: 'a', deviceId: 'new-phone', deviceToken: 'new-token' }) }; });
    const pairing = f.controller.pair('https://a.test/pair#code=synthetic'); await started;
    f.connectors[0].emit({ kind: 'failed', reason: 'unpaired', message: 'Old pairing ended' }); answer(); await pairing;
    await jest.advanceTimersByTimeAsync(0);
    expect(await f.preferences.credentials.readToken('a')).toEqual({ deviceId: 'new-phone', deviceToken: 'new-token' });
    expect(f.controller.getSnapshot().machines[0].state).toBe('paired'); expect(f.storage.deleteItemAsync).not.toHaveBeenCalled();
  } finally { f.controller.dispose(); }
});
test('a partial preference write leaves the previously committed machine choice available after relaunch', async () => {
  const f = fixture();
  try {
    await f.controller.ready; await f.preferences.machine.write('a');
    f.files.write.mockImplementationOnce((name, text) => { f.documents.set(name, text.slice(0, 4)); throw new Error('Interrupted'); });
    await expect(f.preferences.machine.write('b')).rejects.toThrow('Interrupted');
    f.preferences.load(); expect(await f.preferences.machine.read()).toBe('a');
  } finally { f.controller.dispose(); }
});
// Defect: the phone pairs and says hello as Minicode, so the daemon serves it Minicode's sessions and refuses minibot.* calls.
test('pairs and connects as MiniBot\'s own app', async () => {
  const f = fixture(), bodies: unknown[] = [];
  f.fetch(async (_url, init) => { bodies.push(JSON.parse(String(init?.body))); return { status: 200, json: async () => ({ environmentId: 'a', deviceId: 'phone-a', deviceToken: 'token-a' }) }; });
  try {
    await f.controller.ready; await f.controller.pair('https://a.test/pair#code=synthetic');
    expect(bodies).toMatchObject([{ device: { app: 'minibot' } }]);
    expect(f.clients.map(client => client.app)).toEqual(['minibot']);
  } finally { f.controller.dispose(); }
});
test('a failed remote identity save stays visible without throwing through the connection listener', async () => {
  const f = fixture();
  try {
    await f.controller.ready; await f.controller.savePairing(paired('a'));
    const status = f.connectors[0].status;
    if (status.kind !== 'open') throw new Error('Fixture did not open');
    f.files.write.mockImplementationOnce(() => { throw new Error('Disk full'); });
    expect(() => f.connectors[0].emit({ ...status, welcome: { ...status.welcome, device: { name: 'Remote name', updatedAt: 10 } } })).not.toThrow();
    expect(f.controller.getSnapshot().error).toBe('Disk full');
    expect(f.preferences.getSnapshot().value.device.name).toBe('Mini iPhone');
  } finally { f.controller.dispose(); }
});
// Defects: a disconnect or a new pairing loses the machine's earlier events, or a restart can't read them back.
test("a machine's history records pairing and disconnect, newest first, and survives a reload", async () => {
  const f = fixture();
  try {
    await f.controller.ready; await f.controller.savePairing(paired('a'));
    await f.controller.disconnect('a');
    await f.controller.savePairing(paired('a'));
    const history = f.controller.getSnapshot().machines[0]?.history;
    expect(history?.map(({ event, actor }) => [event, actor])).toEqual([['paired', undefined], ['disconnected', 'this'], ['paired', undefined]]);
    await f.controller.reload();
    expect(f.controller.getSnapshot().machines[0]?.history).toEqual(history);
  } finally { f.controller.dispose(); }
});
// Defect: the Appearance choice lasts only until the app restarts, or an older preferences file hides the pickers.
test('Show model picker defaults on and survives a reload', async () => {
  const f = fixture();
  try {
    await f.controller.ready;
    expect(f.preferences.modelPicker.shown()).toBe(true);
    f.preferences.modelPicker.set(false);
    await f.controller.reload();
    expect(f.preferences.modelPicker.shown()).toBe(false);
  } finally { f.controller.dispose(); }
});
test('another machine status update cannot hide an unsaved pairing failure', async () => {
  const f = fixture();
  try {
    await f.controller.ready; await f.controller.savePairing(paired('a'));
    jest.mocked(f.storage.setItemAsync).mockRejectedValueOnce(new Error('Keychain locked'));
    await expect(f.controller.savePairing(paired('b'))).rejects.toThrow('Keychain locked');
    f.connectors[0].emit(f.connectors[0].status);
    expect(f.controller.getSnapshot().error).toContain('Keychain locked');
    expect(f.controller.getSnapshot().unsaved).toBe(true); expect(f.connectors).toHaveLength(1);
  } finally { f.controller.dispose(); }
});
// Defect (review L5): this phone's own identity save was only tested through a stub, so pushing to a machine that isn't
// connected, or under another device's id, would go unnoticed. It saves here first and reaches only the open machines.
test("saves this phone's identity here and sets it only on the machines open now, under this phone's id there", async () => {
  const f = fixture();
  try {
    await f.controller.ready;
    await f.controller.savePairing(paired('a')); await f.controller.savePairing(paired('b'));
    f.connectors[1].emit({ kind: 'failed', reason: 'disconnected', message: 'Synthetic offline' });
    const calls = f.connectors.map(connector => jest.spyOn(connector, 'call'));
    // The synthetic machine has no device 'phone-a', so its refusal comes back named, as a real machine's would.
    expect(await f.controller.saveIdentity({ name: 'Desk Phone', icon: 'rocket' })).toEqual([{ environmentId: 'a', name: 'a', message: 'unknown device' }]);
    expect(f.preferences.getSnapshot().value.device).toMatchObject({ name: 'Desk Phone', icon: 'rocket' });
    expect(calls[0]).toHaveBeenCalledWith('auth.devices.update', { deviceId: 'phone-a', name: 'Desk Phone', icon: 'rocket' }, expect.objectContaining({ env: 'a' }));
    expect(calls[1]).not.toHaveBeenCalled();
  } finally { f.controller.dispose(); }
});


const LOCKED_READ = "Calling the 'getValueWithKeyAsync' function has failed → Caused by: KeyChainException: User interaction is not allowed.";
const savedMachine = (failures: Error[]): Seed => ({ values, files, storage }) => {
  createMinibotPreferences({ files }).update({ machines: [{ environmentId: 'a', baseUrl: 'https://a.test', name: 'a', state: 'paired', history: [] }] });
  values.set('minibot.machineToken.v1.a', JSON.stringify({ deviceId: 'phone-a', deviceToken: 'synthetic-a' }));
  for (const failure of failures) jest.mocked(storage.getItemAsync).mockRejectedValueOnce(failure);
};
test('a token read the locked Keychain refuses is no error, and the next activation reads again and connects', async () => {
  const f = fixture(savedMachine([new Error(LOCKED_READ)]));
  try {
    await expect(f.controller.ready).rejects.toThrow('User interaction is not allowed');
    expect(f.controller.getSnapshot().error).toBeUndefined();
    expect(f.connectors).toHaveLength(0);
    expect(f.controller.getSnapshot().machines.map(machine => machine.state)).toEqual(['paired']);
    f.activate(); await f.controller.ready;
    expect(f.connectors).toHaveLength(1); expect(f.controller.getSnapshot().error).toBeUndefined();
    const reads = jest.mocked(f.storage.getItemAsync).mock.calls.length;
    f.activate(); await jest.advanceTimersByTimeAsync(0);
    expect(jest.mocked(f.storage.getItemAsync).mock.calls.length).toBe(reads); expect(f.connectors).toHaveLength(1);
  } finally { f.controller.dispose(); }
});
test('a lasting token-read failure stays visible until an activation reads the machines', async () => {
  const failure = new Error('KeyChainException: I/O error.');
  const f = fixture(savedMachine([failure, failure]));
  try {
    await expect(f.controller.ready).rejects.toThrow('I/O error');
    expect(f.controller.getSnapshot().error).toBe('KeyChainException: I/O error.');
    f.activate(); await expect(f.controller.ready).rejects.toThrow('I/O error');
    expect(f.controller.getSnapshot().error).toBe('KeyChainException: I/O error.'); expect(f.connectors).toHaveLength(0);
    f.activate(); await f.controller.ready;
    expect(f.controller.getSnapshot().error).toBeUndefined(); expect(f.connectors).toHaveLength(1);
  } finally { f.controller.dispose(); }
});
