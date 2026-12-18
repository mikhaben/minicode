/* eslint-disable @typescript-eslint/no-require-imports */
jest.mock('expo-crypto', () => ({ randomUUID: () => 'native-uuid' }));

test('native boot supplies UUIDs when Hermes has no Web Crypto', () => {
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'crypto');
  try {
    Object.defineProperty(globalThis, 'crypto', { configurable: true, value: undefined });
    jest.isolateModules(() => { require('./runtime'); });
    expect(globalThis.crypto.randomUUID()).toBe('native-uuid');
  } finally {
    if (previous) Object.defineProperty(globalThis, 'crypto', previous);
  }
});

test('native boot preserves an existing UUID implementation', () => {
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'crypto');
  const randomUUID = jest.fn(() => 'existing-uuid');
  try {
    Object.defineProperty(globalThis, 'crypto', { configurable: true, value: { randomUUID } });
    jest.isolateModules(() => { require('./runtime'); });
    expect(globalThis.crypto.randomUUID()).toBe('existing-uuid');
  } finally {
    if (previous) Object.defineProperty(globalThis, 'crypto', previous);
  }
});
