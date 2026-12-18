import * as SecureStore from 'expo-secure-store';
import * as Crypto from 'expo-crypto';
import { createCredentialRepository, type SecureStorage, type MachineToken } from '@minicode/platform-native';

export type { SecureStorage, MachineToken };
export function credentialRepository(storage: SecureStorage = SecureStore) {
  return createCredentialRepository({ namespace: 'minicode', storage, randomBytes: () => Crypto.getRandomBytes(16) });
}
export function readToken(environmentId: string, storage: SecureStorage = SecureStore): Promise<MachineToken | undefined> {
  return credentialRepository(storage).readToken(environmentId);
}
export function saveToken(environmentId: string, token: MachineToken, storage: SecureStorage = SecureStore): Promise<void> {
  return credentialRepository(storage).saveToken(environmentId, token);
}
export function deleteToken(environmentId: string, storage: SecureStorage = SecureStore): Promise<void> {
  return credentialRepository(storage).deleteToken(environmentId);
}
