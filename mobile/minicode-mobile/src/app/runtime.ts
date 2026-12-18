import { Appearance } from 'react-native';
import { randomUUID } from 'expo-crypto';

if (typeof globalThis.crypto === 'undefined') {
  Object.defineProperty(globalThis, 'crypto', { value: { randomUUID }, configurable: true });
} else if (typeof globalThis.crypto.randomUUID !== 'function') {
  Object.defineProperty(globalThis.crypto, 'randomUUID', { value: randomUUID, configurable: true });
}

// The launch screen follows the system appearance; the app itself is dark, so keyboards, alerts
// and other native chrome stay dark after launch.
Appearance.setColorScheme('dark');
