import { WHEN_UNLOCKED_THIS_DEVICE_ONLY } from 'expo-secure-store';
import type * as SecureStore from 'expo-secure-store';
import { lanRoute, type LanRoute } from '@minicode/host/connector';
import type { NativeConnectionOptions } from './connections';

export type SecureStorage = Pick<typeof SecureStore, 'getItemAsync' | 'setItemAsync' | 'deleteItemAsync'>;
export type MachineToken = { deviceId: string; deviceToken: string; lan?: LanRoute };
export type CredentialRepository = ReturnType<typeof createCredentialRepository>;
type CredentialOptions = { namespace: string; storage: SecureStorage; randomBytes: () => Uint8Array };
const repositories = new WeakMap<SecureStorage, Map<string, ReturnType<typeof buildRepository>>>();
export function keychainInteractionNotAllowed(error: unknown): boolean {
  return String(error instanceof Error ? error.message : error).includes('User interaction is not allowed');
}
export function loadUntilRead(appState: Pick<NativeConnectionOptions['appState'], 'addEventListener'>, load: () => Promise<void>): { run(): Promise<void>; stop(): void } {
  let running: Promise<void> | undefined, read = false, retryOnFailure = false;
  function run(): Promise<void> {
    running ??= load().then(() => { read = true; }, (error: unknown) => { read = false; throw error; }).finally(() => {
      running = undefined;
      const retry = retryOnFailure;
      retryOnFailure = false;
      if (retry && !read) run().catch(() => {});
    });
    return running;
  }
  const subscription = appState.addEventListener('change', state => {
    if (state !== 'active' || read) return;
    if (running) retryOnFailure = true;
    else run().catch(() => {});
  });
  run().catch(() => {});
  return { run, stop: () => { retryOnFailure = false; subscription.remove(); } };
}
export function createCredentialRepository(options: CredentialOptions) {
  let namespaces = repositories.get(options.storage);
  if (!namespaces) { namespaces = new Map(); repositories.set(options.storage, namespaces); }
  let repository = namespaces.get(options.namespace);
  if (!repository) { repository = buildRepository(options); namespaces.set(options.namespace, repository); }
  return repository;
}
function buildRepository({ namespace, storage, randomBytes }: CredentialOptions) {
  if (!/^[\w.-]+$/.test(namespace)) throw new Error('A credential namespace is required');
  const options = { keychainAccessible: WHEN_UNLOCKED_THIS_DEVICE_ONLY };
  const key = (environmentId: string) => {
    if (!/^[\w.-]+$/.test(environmentId)) throw new Error('Environment ID cannot be used as a SecureStore key');
    return `${namespace}.machineToken.v1.${environmentId}`;
  };
  let queue = Promise.resolve(), creating: Promise<string> | undefined;
  function serialize<T>(action: () => Promise<T>): Promise<T> {
    const result = queue.then(action); queue = result.then(() => {}, () => {}); return result;
  }
  async function readToken(environmentId: string): Promise<MachineToken | undefined> {
    const raw = await storage.getItemAsync(key(environmentId), options);
    try {
      const value: unknown = JSON.parse(raw ?? 'null');
      if (value && typeof value === 'object' && 'deviceId' in value && typeof value.deviceId === 'string' && 'deviceToken' in value && typeof value.deviceToken === 'string') {
        const lan = 'lan' in value ? lanRoute(value.lan) : undefined;
        return { deviceId: value.deviceId, deviceToken: value.deviceToken, ...(lan ? { lan } : {}) };
      }
    } catch {}
    return undefined;
  }
  async function writeToken(environmentId: string, token: MachineToken): Promise<void> {
    try { await storage.setItemAsync(key(environmentId), JSON.stringify(token), options); }
    catch (error) { throw new Error(`Could not save the machine's token: ${String(error instanceof Error ? error.message : error).split(token.deviceToken).join('[redacted]')}`); }
  }
  return {
    readToken,
    saveToken(environmentId: string, token: MachineToken): Promise<void> {
      const captured = { deviceId: token.deviceId, deviceToken: token.deviceToken };
      return serialize(() => writeToken(environmentId, captured));
    },
    saveLan(environmentId: string, expectedToken: string, lan: LanRoute | undefined): Promise<void> {
      return serialize(async () => {
        const token = await readToken(environmentId);
        if (token?.deviceToken !== expectedToken || token.lan?.host === lan?.host && token.lan?.port === lan?.port && token.lan?.certSha256 === lan?.certSha256) return;
        await writeToken(environmentId, { deviceId: token.deviceId, deviceToken: token.deviceToken, ...(lan ? { lan } : {}) });
      });
    },
    deleteToken(environmentId: string): Promise<void> { return serialize(() => storage.deleteItemAsync(key(environmentId), options)); },
    deleteIfCurrent(environmentId: string, expectedToken: string): Promise<boolean> {
      return serialize(async () => {
        if ((await readToken(environmentId))?.deviceToken !== expectedToken) return false;
        await storage.deleteItemAsync(key(environmentId), options); return true;
      });
    },
    deviceKey(): Promise<string> {
      creating ??= (async () => {
        try {
          const name = `${namespace}.deviceKey.v1`;
          const saved = await storage.getItemAsync(name, options);
          if (saved) return saved;
          // Protocol device keys are 22–64 base64url characters; 16 random bytes give 22 (D07).
          const value = btoa(String.fromCharCode(...randomBytes())).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
          await storage.setItemAsync(name, value, options); return value;
        } finally { creating = undefined; }
      })();
      return creating;
    },
  };
}
