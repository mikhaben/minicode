import { deleteToken, readToken, saveToken, type SecureStorage } from './pairedHosts';

const token = { deviceId: 'phone-1', deviceToken: 'secret-token' };
function memory() {
  const values = new Map<string, string>();
  const storage: SecureStorage = {
    getItemAsync: jest.fn(async key => values.get(key) ?? null),
    setItemAsync: jest.fn(async (key, value) => { values.set(key, value); }),
    deleteItemAsync: jest.fn(async key => { values.delete(key); }),
  };
  return { values, storage };
}

// Defect: a token saved under a key other than its machine's, or readable on another device, so a
// machine loses its credential or the credential leaves this iPhone in a backup.
test("a machine's token round-trips under its environment id with the this-device policy", async () => {
  const { values, storage } = memory();
  await saveToken('atlas-env', token, storage);
  expect([...values.keys()]).toEqual(['minicode.machineToken.v1.atlas-env']);
  for (const call of jest.mocked(storage.setItemAsync).mock.calls) expect(call[2]).toEqual({ keychainAccessible: 7 });
  expect(await readToken('atlas-env', storage)).toEqual(token);
  await deleteToken('atlas-env', storage);
  expect(await readToken('atlas-env', storage)).toBeUndefined();
  await expect(saveToken('../escape', token, storage)).rejects.toThrow('Environment ID cannot be used as a SecureStore key');
});

// Defect: a failed save echoes the token into an error the page shows, or poisons the write queue
// so the retry never runs.
test('a failed save names no token and the next save still runs', async () => {
  const { storage } = memory();
  jest.mocked(storage.setItemAsync).mockRejectedValueOnce(new Error('Keychain locked: secret-token'));
  await expect(saveToken('atlas-env', token, storage)).rejects.toThrow("Could not save the machine's token: Keychain locked: [redacted]");
  await saveToken('atlas-env', token, storage);
  expect(await readToken('atlas-env', storage)).toEqual(token);
});
