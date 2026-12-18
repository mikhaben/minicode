import 'expo';
import './runtime';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react-native';
import App from '../../App';
import { machineStatus, reconnectMachine } from './hostRuntime';
import { pump } from '../testing/home';
import { backTo, openMachine, openMachines, pair, wire, type Wire } from '../testing/hostWire';
import { disposeMachineData } from '../data/sourceData';
import { loadPrefsSync, updatePrefs } from '../data/prefs';

beforeEach(() => { loadPrefsSync(); updatePrefs({ undoSend: false }); });

const originalFetch = globalThis.fetch;
const originalSocket = globalThis.WebSocket;
afterEach(() => { globalThis.fetch = originalFetch; globalThis.WebSocket = originalSocket; jest.clearAllMocks(); disposeMachineData(); });

async function openChat(fixture: Wire) {
  await pump(fixture.scheduler);
  await fireEvent.press(await screen.findByRole('button', { name: /^Polish the session sidebar, / }));
  await pump(fixture.scheduler);
  return screen.findByLabelText('Message');
}

// Root D20, D21. Defects: pairing saves the machine but never connects it, connects with another
// client's identity, or Home stays on the empty state.
test('pairing through Add a machine connects it with the phone identity and Home shows it', async () => {
  const fixture = wire(); await render(<App />); await pair();
  expect(fixture.hellos).toEqual([expect.objectContaining({ kind: 'mobile', id: expect.stringMatching(/^phone-1:.+/) })]);
  await openMachines();
  expect(screen.getByRole('button', { name: 'demo' })).toHaveAccessibilityValue({ text: 'Online' });
});

// Root D18, D20. Defects: a relaunch forgets the machine or does not connect it again, or keeps the
// sessions it showed before the app closed instead of reading the ones created meanwhile.
test('a paired machine is connected again on relaunch and reads sessions created while the app was closed', async () => {
  const fixture = wire(); await render(<App />); await pair();
  expect(fixture.subscriptions.filter(entry => entry.topic === 'projects')).toHaveLength(1);
  await screen.unmount();
  const project = await fixture.remote.call('projects.open', { cwd: '/new-project' });
  await fixture.remote.call('sessions.create', { projectId: project.id, harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised', initialMessage: { text: 'Created while closed' } });
  await render(<App />);
  await pump(fixture.scheduler);
  expect(fixture.sockets).toHaveLength(2);
  expect(await screen.findByRole('button', { name: /Created while closed/ })).toBeOnTheScreen();
});

// Root E03, E36. Defects: an unconfirmed send is lost when its socket drops, the machine page
// lists another machine's commands, or its Retry resends with new params or to another machine.
test("the machine page lists its machine's unconfirmed send and retries it under the same id", async () => {
  const fixture = wire('demo'); await render(<App />); await pair(false);
  await fireEvent.changeText(await openChat(fixture), 'Retry from Machines');
  fixture.suppressSend();
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await act(async () => { reconnectMachine('remote-env'); for (let index = 0; index < 10; index++) await Promise.resolve(); });
  await waitFor(() => expect(machineStatus('remote-env').kind).toBe('open'));
  await backTo('Home'); await openMachine();
  await fireEvent.press(await screen.findByRole('button', { name: 'Retry sessions.send' }));
  await waitFor(() => expect(screen.queryByRole('header', { name: 'Unsent commands' })).not.toBeOnTheScreen());
  expect(fixture.commands).toHaveLength(2);
  expect(fixture.commands[1]).toEqual(fixture.commands[0]);
  expect(fixture.requests.filter(entry => entry.method === 'sessions.send').every(entry => entry.env === 'remote-env')).toBe(true);
});
