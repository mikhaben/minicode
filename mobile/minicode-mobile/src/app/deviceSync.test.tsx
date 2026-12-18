import 'expo';
import './runtime';
import { act, render, screen } from '@testing-library/react-native';
import App from '../../App';
import { reconnectMachine } from './hostRuntime';
import { pump } from '../testing/home';
import { pair, wire, type Wire } from '../testing/hostWire';
import { prefsSnapshot, updatePrefs } from '../data/prefs';
import { disposeMachineData } from '../data/sourceData';

const originalFetch = globalThis.fetch;
const originalSocket = globalThis.WebSocket;
afterEach(() => { globalThis.fetch = originalFetch; globalThis.WebSocket = originalSocket; jest.clearAllMocks(); disposeMachineData(); });

/** The machine's connection opens again: a new hello and welcome. */
async function reconnect(fixture: Wire) {
  await act(async () => { reconnectMachine('remote-env'); });
  await pump(fixture.scheduler);
}
const device = () => prefsSnapshot().prefs.device;

// D252, owner 2026-10-14. Defects: a rename made on the Mac never reaches the iPhone, or an older
// copy on a machine overwrites a newer edit made on the iPhone.
test('a newer rename made on a machine reaches the iPhone on its next connect; an older one does not', async () => {
  updatePrefs({ device: { name: 'Robin’s iPhone', updatedAt: 5000 } });
  const fixture = wire(); await render(<App />); await pair();
  fixture.recordDevice({ name: 'Old name', icon: 'laptop', updatedAt: 4000 });
  await reconnect(fixture);
  expect(device()).toEqual({ name: 'Robin’s iPhone', updatedAt: 5000 });
  fixture.recordDevice({ name: 'Kitchen phone', icon: 'phone', updatedAt: 6000 });
  await reconnect(fixture);
  expect(device()).toEqual({ name: 'Kitchen phone', icon: 'phone', updatedAt: 6000 });
  // The next hello brings the adopted copy, which the phone's other machines then take.
  await reconnect(fixture);
  expect(fixture.hellos.at(-1)).toMatchObject({ device: { name: 'Kitchen phone', icon: 'phone', updatedAt: 6000 } });
  expect(screen.queryByText('Old name')).not.toBeOnTheScreen();
});
