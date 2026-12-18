import 'expo';
import '../app/runtime';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react-native';
import App from '../../App';
import { machineCaches } from '../data/clientRuntime';
import { disposeMachineData } from '../data/sourceData';
import { fakeFileSystem } from '../testing/fakeFileSystem';
import { pump } from '../testing/home';
import { pair, pasteLink, wire } from '../testing/hostWire';
import { savedMachines } from '../data/machineList';
import { swipeBack } from '../testing/navigation';

const originalFetch = globalThis.fetch;
const originalSocket = globalThis.WebSocket;
afterEach(() => { globalThis.fetch = originalFetch; globalThis.WebSocket = originalSocket; jest.restoreAllMocks(); disposeMachineData(); });

// Owner item 2: "Tokens and secrets never enter the cache". Defect: the offline cache stores the
// pairing's device token or the connection with it, so the phone's purgeable cache folder holds a
// credential for the machine.
test('the offline caches of a paired machine hold its data and never its device token', async () => {
  const fixture = wire('demo'); await render(<App />); await pair(false);
  await fireEvent.press(screen.getByRole('button', { name: /^Polish the session sidebar, / }));
  await pump(fixture.scheduler);
  await swipeBack();
  await pump(fixture.scheduler);
  const token = JSON.parse([...fixture.values.values()].find(value => value.includes('deviceToken'))!).deviceToken as string;
  machineCaches.flush();
  const cached = fakeFileSystem.files().filter(uri => uri.startsWith(fakeFileSystem.roots.cache) && uri.endsWith('.json'));
  expect(cached.some(uri => uri.includes('/transcripts/') && !uri.endsWith('/index.json'))).toBe(true);
  expect(cached.some(uri => uri.includes('/lists/'))).toBe(true);
  expect(cached.some(uri => uri.includes('/values/'))).toBe(true);
  for (const uri of cached) expect(fakeFileSystem.readText(uri)).not.toContain(token);
  const transcript = cached.find(uri => uri.includes('/transcripts/') && !uri.endsWith('/index.json'))!;
  expect(Object.keys(JSON.parse(fakeFileSystem.readText(transcript)!)).sort()).toEqual(['cursor', 'machineKey', 'session', 'sessionId', 'v']);
});

// Review F4#1. Defect: a chat left open while its machine unpairs stays on its loading state for
// good once the machine is paired again, or shows a cached copy that no longer follows the session.
test('a chat open while its machine unpairs shows the session again once the machine is paired again', async () => {
  const fixture = wire('demo'); await render(<App />); await pair(false);
  await fireEvent.press(screen.getByRole('button', { name: /^Polish the session sidebar, / }));
  await pump(fixture.scheduler);
  expect(await screen.findByText('Polish the session sidebar and explain the changes.')).toBeOnTheScreen();
  await act(async () => { fixture.sockets.at(-1)!.frame({ t: 'bye', reason: 'revoked', message: 'This device was revoked', supported: [1] }); });
  await waitFor(() => expect(savedMachines()[0]?.state).toBe('disconnected'));
  await fireEvent.press(await screen.findByRole('button', { name: 'Connect' }));
  await pasteLink('https://host.example/pair#code=again');
  await fireEvent.press(screen.getByRole('button', { name: 'Pair' }));
  await fireEvent.press(await screen.findByRole('button', { name: 'Done' }));
  await pump(fixture.scheduler);
  expect(await screen.findByText('Polish the session sidebar and explain the changes.')).toBeOnTheScreen();
  expect(screen.getByLabelText('Message')).toHaveProp('editable', true);
  await waitFor(() => expect(screen.getByLabelText('sidebar.png').props.source?.uri).toMatch(/^file:\/\//));
  await act(async () => { await fixture.remote.call('sessions.send', { sessionId: 'session-rich', text: 'Sent after the new pairing' }); });
  await pump(fixture.scheduler);
  expect(await screen.findByText('Sent after the new pairing')).toBeOnTheScreen();
});
