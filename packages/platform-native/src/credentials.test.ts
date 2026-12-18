import { createCredentialRepository, keychainInteractionNotAllowed, loadUntilRead, type SecureStorage } from './credentials';

function memory() {
  const values = new Map<string, string>();
  const storage: SecureStorage = {
    getItemAsync: jest.fn(async key => values.get(key) ?? null),
    setItemAsync: jest.fn(async (key, value) => { values.set(key, value); }),
    deleteItemAsync: jest.fn(async key => { values.delete(key); }),
  };
  return { storage, values };
}
test('MiniBot never adopts Minicode identity or credentials even with the same environment ID and storage', async () => {
  const f = memory();
  f.values.set('minicode.deviceKey.v1', 'minicode-device');
  f.values.set('minicode.machineToken.v1.same', JSON.stringify({ deviceId: 'minicode', deviceToken: 'minicode-secret' }));
  const repo = createCredentialRepository({ namespace: 'minibot', storage: f.storage, randomBytes: () => new Uint8Array(16).fill(1) });
  expect(await repo.readToken('same')).toBeUndefined();
  expect(await repo.deviceKey()).not.toBe('minicode-device');
  await repo.saveToken('same', { deviceId: 'minibot', deviceToken: 'minibot-secret' });
  expect([...f.values.keys()].sort()).toEqual(['minibot.deviceKey.v1', 'minibot.machineToken.v1.same', 'minicode.deviceKey.v1', 'minicode.machineToken.v1.same']);
  await repo.deleteToken('same');
  expect(f.values.get('minicode.machineToken.v1.same')).toContain('minicode-secret');
});
test('a queued stale rejection cannot delete the token a newer pairing saved', async () => {
  const f = memory(), repo = createCredentialRepository({ namespace: 'minibot', storage: f.storage, randomBytes: () => new Uint8Array(16) });
  await repo.saveToken('a', { deviceId: 'old', deviceToken: 'old-token' });
  const save = repo.saveToken('a', { deviceId: 'new', deviceToken: 'new-token' });
  const rejected = repo.deleteIfCurrent('a', 'old-token');
  await save; expect(await rejected).toBe(false);
  expect(await repo.readToken('a')).toEqual({ deviceId: 'new', deviceToken: 'new-token' });
});
test('a refused secure save redacts its token and does not poison later writes', async () => {
  const f = memory(), repo = createCredentialRepository({ namespace: 'minibot', storage: f.storage, randomBytes: () => new Uint8Array(16) });
  jest.mocked(f.storage.setItemAsync).mockRejectedValueOnce(new Error('Locked planted-secret'));
  await expect(repo.saveToken('a', { deviceId: 'a', deviceToken: 'planted-secret' })).rejects.toThrow('Locked [redacted]');
  await repo.saveToken('a', { deviceId: 'a', deviceToken: 'next' });
  expect(await repo.readToken('a')).toEqual({ deviceId: 'a', deviceToken: 'next' });
});
test('successive source owners share device-key creation and serialize writes to the same namespace', async () => {
  const f = memory();
  let releaseRead!: () => void;
  const blockedRead = new Promise<void>(resolve => { releaseRead = resolve; });
  jest.mocked(f.storage.getItemAsync).mockImplementationOnce(async () => { await blockedRead; return null; });
  const a = createCredentialRepository({ namespace: 'minibot', storage: f.storage, randomBytes: () => new Uint8Array(16).fill(1) });
  const b = createCredentialRepository({ namespace: 'minibot', storage: f.storage, randomBytes: () => new Uint8Array(16).fill(2) });
  const firstKey = a.deviceKey(), nextKey = b.deviceKey(); releaseRead();
  expect(await firstKey).toBe(await nextKey);
  let releaseWrite!: () => void, started!: () => void;
  const began = new Promise<void>(resolve => { started = resolve; });
  jest.mocked(f.storage.setItemAsync).mockImplementationOnce(async (key, value) => {
    started(); await new Promise<void>(resolve => { releaseWrite = resolve; }); f.values.set(key, value);
  });
  const old = a.saveToken('a', { deviceId: 'old', deviceToken: 'old-token' }); await began;
  const replacement = b.saveToken('a', { deviceId: 'new', deviceToken: 'new-token' });
  releaseWrite(); await old; await replacement;
  expect(await b.readToken('a')).toEqual({ deviceId: 'new', deviceToken: 'new-token' });
});

const LOCKED_READ = "Calling the 'getValueWithKeyAsync' function has failed (at ExpoModulesCore/AsyncFunctionDefinition.swift:123) → Caused by: KeyChainException: User interaction is not allowed. (at ExpoSecureStore/SecureStoreModule.swift:168)";
test("expo-secure-store's errSecInteractionNotAllowed read (ios/SecureStoreExceptions.swift) reads as locked, and no other failure does", () => {
  expect(keychainInteractionNotAllowed(new Error(LOCKED_READ))).toBe(true);
  expect(keychainInteractionNotAllowed(LOCKED_READ)).toBe(true);
  expect(keychainInteractionNotAllowed(new Error('Calling the \'getValueWithKeyAsync\' function has failed → Caused by: KeyChainException: I/O error.'))).toBe(false);
  expect(keychainInteractionNotAllowed(undefined)).toBe(false);
});
const flush = () => new Promise(resolve => setImmediate(resolve));
function activations() {
  const listeners = new Set<(state: string) => void>();
  return {
    appState: { addEventListener: (_event: 'change', listener: (state: string) => void) => { listeners.add(listener); return { remove: () => { listeners.delete(listener); } }; } },
    emit: (state: string) => { for (const listener of [...listeners]) listener(state); },
    listening: () => listeners.size,
  };
}
test('a failed load runs again on the next activation only, once at a time, and never after it read', async () => {
  const app = activations();
  const outcomes = [new Error(LOCKED_READ), new Error('I/O error.')];
  let release!: () => void;
  const load = jest.fn(() => {
    const failure = outcomes.shift();
    if (failure) return Promise.reject(failure);
    return new Promise<void>(resolve => { release = resolve; });
  });
  const loading = loadUntilRead(app.appState, load);
  await flush();
  expect(load).toHaveBeenCalledTimes(1);
  app.emit('background'); app.emit('inactive');
  await flush();
  expect(load).toHaveBeenCalledTimes(1);
  app.emit('active');
  await flush();
  expect(load).toHaveBeenCalledTimes(2);
  app.emit('active'); app.emit('active');
  await flush();
  expect(load).toHaveBeenCalledTimes(3);
  release(); await loading.run();
  app.emit('active');
  expect(load).toHaveBeenCalledTimes(3);
  loading.stop();
  expect(app.listening()).toBe(0);
});
test('a load run by hand after the list was read reads again, and its failure is retried on the next activation', async () => {
  const app = activations();
  const load = jest.fn(async () => {});
  const loading = loadUntilRead(app.appState, load);
  await loading.run();
  expect(load).toHaveBeenCalledTimes(1);
  load.mockRejectedValueOnce(new Error('Disk full'));
  await expect(loading.run()).rejects.toThrow('Disk full');
  app.emit('active');
  await flush();
  expect(load).toHaveBeenCalledTimes(3);
  loading.stop();
});

test('foregrounding during a locked read retries once if that read fails', async () => {
  const app = activations();
  let fail!: (error: Error) => void;
  const load = jest.fn()
    .mockImplementationOnce(() => new Promise<void>((_, reject) => { fail = reject; }))
    .mockRejectedValue(new Error(LOCKED_READ));
  const loading = loadUntilRead(app.appState, load);
  app.emit('active');
  expect(load).toHaveBeenCalledTimes(1);
  fail(new Error(LOCKED_READ));
  await flush();
  expect(load).toHaveBeenCalledTimes(2);
  await flush();
  expect(load).toHaveBeenCalledTimes(2);
  loading.stop();
});
