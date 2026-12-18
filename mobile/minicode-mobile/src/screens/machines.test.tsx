import 'expo';
import '../app/runtime';
import { act, fireEvent, render, renderHook, screen, waitFor, within } from '@testing-library/react-native';
import { HISTORY_PAGE, defaultMachineIcon } from '@minicode/core';
import { DEFAULT_APPEARANCE, deriveTheme } from '@minicode/theme';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { Machine as SshMachine } from '@minicode/protocol';
import App from '../../App';
import * as hostRuntime from '../app/hostRuntime';
import { navigationRef } from '../app/AppNavigator';
import { savedMachines } from '../data/machineList';
import { disposeMachineData } from '../data/sourceData';
import { updatePrefs } from '../data/prefs';
import * as Clipboard from 'expo-clipboard';
import * as SecureStore from 'expo-secure-store';
import { MOCK_MACHINE, serveMachines } from '../testing/machines';
import type { ConnectionTone } from '@minicode/core';
import { useMachineIcon } from '../ui/MachineIcon';
import { pump } from '../testing/home';
import { backTo, openMachine, openMachines, pair, pasteLink, sheetFrames, wire } from '../testing/hostWire';

const originalFetch = globalThis.fetch;
const originalSocket = globalThis.WebSocket;
afterEach(() => { globalThis.fetch = originalFetch; globalThis.WebSocket = originalSocket; jest.restoreAllMocks(); jest.clearAllMocks(); disposeMachineData(); });

const atlas: SshMachine = { id: 'machine-atlas', name: 'atlas-vm', ssh: { target: 'me@atlas' }, environmentId: 'atlas-env', target: 'linux-x64', createdAt: 1, connection: 'connected', build: 'b', protocol: 1 };
/**
 * The Machines row of `name` (owner 2026-10-14: "we simply can show dot before name"): a dot of
 * `tone` and the status spoken, with no status word drawn.
 */
function expectMachineRow(name: string, status: string, tone: ConnectionTone) {
  const row = screen.getByRole('button', { name });
  expect(row).toHaveAccessibilityValue({ text: status });
  expect(within(row).getByTestId(`dot-${tone}`)).toBeOnTheScreen();
  expect(within(row).queryByText(status)).not.toBeOnTheScreen();
}
/** Any connection Card's label (D15). */
const BANNER = /^(Disconnected from|demo is offline|demo needs pairing)/;

// Root D21. Defects: a paired machine's own SSH machines listed as this iPhone's, or a machine
// without its address and status.
test("Machines lists this iPhone's machines with address and status, never their SSH machines", async () => {
  wire('empty', { ssh: [atlas] });
  await render(<App />); await pair();
  await openMachines();
  const row = within(await screen.findByRole('button', { name: 'demo' }));
  expect(row.getByText('macOS · arm64 · host.example')).toBeOnTheScreen();
  expectMachineRow('demo', 'Online', 'on');
  expect(screen.queryByRole('button', { name: 'atlas-vm' })).not.toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Add a machine' })).toBeOnTheScreen();
});

// Owner, 2026-10-14. Defects: a machine named by the address it was paired at, a name it set
// not shown, or a rename or a cleared name on the machine not reaching this iPhone and its saved list.
test('a machine is named as its backend calls itself, else by its host name, never by its address, and follows a rename', async () => {
  const fixture = wire(); await render(<App />); await pair();
  await openMachines();
  expect(await screen.findByRole('button', { name: 'demo' })).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'host.example' })).not.toBeOnTheScreen();
  await act(async () => { await fixture.remote.call('backend.identity.set', { name: 'Studio' }); });
  await pump(fixture.scheduler);
  expect(await screen.findByRole('button', { name: 'Studio' })).toBeOnTheScreen();
  expect(savedMachines()[0]?.name).toBe('Studio');
  await act(async () => { await fixture.remote.call('backend.identity.set', { clearName: true }); });
  await pump(fixture.scheduler);
  expect(await screen.findByRole('button', { name: 'demo' })).toBeOnTheScreen();
  expect(savedMachines()[0]?.name).toBe('demo');
});

// Owner item 3 (first render from cache). Defect: after a restart the machine's system line is
// missing until the machine answers, so the Machines row and page render without it and it pops in.
test('the system a machine described stays on its row after a restart, before the machine answers, whose row has no state word or online dot yet', async () => {
  const fixture = wire('empty'); await render(<App />); await pair();
  expect(savedMachines()[0]?.system).toBe('macOS · arm64');
  await screen.unmount();
  fixture.holdDials();
  await render(<App />);
  await openMachines();
  const row = within(await screen.findByRole('button', { name: 'demo' }));
  expect(row.getByText('macOS · arm64 · host.example')).toBeOnTheScreen();
  const unheard = screen.getByRole('button', { name: 'demo' });
  expect(unheard.props.accessibilityValue?.text).toBeUndefined();
  expect(within(unheard).getByTestId('dot-off')).toBeOnTheScreen();
  expect(within(unheard).queryByTestId('dot-on')).not.toBeOnTheScreen();
  expect(within(unheard).queryByText(/Online|Connecting/)).not.toBeOnTheScreen();
});

// Defect: Copy debug info copies nothing, or leaves out a machine's id, build and connection.
test('Copy debug info copies this app and each machine', async () => {
  wire(); await render(<App />); await pair();
  await openMachines();
  await fireEvent.press(await screen.findByRole('button', { name: 'Copy debug info' }));
  const copied = jest.mocked(Clipboard.setStringAsync).mock.lastCall![0];
  expect(copied).toContain('App: Minicode');
  expect(copied).toContain('Machine: demo');
  expect(copied).toContain('Id: remote-env');
  expect(copied).toContain('Connection: open');
  expect(copied).toContain('Backend: mock');
});
// Defect: the phone never says which backend a machine runs.
test('a connected machine shows its backend build', async () => {
  wire(); await render(<App />); await pair();
  await openMachine();
  expect(await screen.findByText('Backend build')).toBeOnTheScreen();
  expect(screen.getByText('mock')).toBeOnTheScreen();
});

// Part 3 I-D4, owner 2026-10-13 ("two actions doing the same; remove the banner"). Defects: a
// connection banner on the machine page beside its own Connect row, or Connect not opening Pair on
// the saved machine, so the machine comes back as another entry.
test('Disconnect leaves the machine page with one Connect and no banner, and Connect pairs the machine again into its entry', async () => {
  const fixture = wire(); await render(<App />); await pair();
  await openMachine();
  await fireEvent.press(screen.getByRole('button', { name: 'Disconnect' }));
  await sheetFrames();
  expect(screen.getByText('This iPhone’s pairing with demo ends. To connect again, you need a new pairing code from demo.')).toBeOnTheScreen();
  await fireEvent.press(screen.getAllByRole('button', { name: 'Disconnect' }).at(-1)!);
  await waitFor(() => expect(fixture.revokes).toEqual([{ deviceId: 'phone-1', env: 'remote-env' }]));
  await act(async () => { fixture.finishRevoke(undefined, true); for (let index = 0; index < 10; index++) await Promise.resolve(); });
  expect(await screen.findByLabelText('Status Disconnected')).toBeOnTheScreen();
  await waitFor(() => expect(savedMachines()[0]?.state).toBe('disconnected'));
  expect(screen.queryByLabelText(BANNER)).not.toBeOnTheScreen();
  expect(screen.getAllByRole('button', { name: 'Connect' })).toHaveLength(1);
  await fireEvent.press(screen.getByRole('button', { name: 'Connect' }));
  expect(within(screen.getByTestId('pair-form')).getByRole('header', { name: 'demo' })).toBeOnTheScreen();
  await fireEvent.changeText(screen.getByLabelText('Pairing link'), 'https://host.example/pair#code=again');
  await fireEvent.press(screen.getByRole('button', { name: 'Continue' }));
  await fireEvent.press(screen.getByRole('button', { name: 'Pair' }));
  await fireEvent.press(await screen.findByRole('button', { name: 'Done' }));
  expect(await screen.findByLabelText('Status Online')).toBeOnTheScreen();
  expect(fixture.sockets).toHaveLength(2);
  expect(savedMachines().map(machine => [machine.environmentId, machine.history.map(event => event.event)])).toEqual([['remote-env', ['paired', 'disconnected', 'paired']]]);
});

// D118. Defects: the history still listed on the machine's page, a page that drops or repeats an
// event at a page boundary, or a "Show older" row that stays after the oldest event.
test("a machine's History opens on its own page, newest first, a page of events at a time", async () => {
  wire(); await render(<App />); await pair();
  const events = [
    { event: 'disconnected' as const, actor: 'this' as const, at: Date.now() },
    ...Array.from({ length: 2 * HISTORY_PAGE + 3 }, (_, index) => ({ event: 'paired' as const, at: Date.now() - (index + 1) * 60_000 })),
    { event: 'accessEnded' as const, at: Date.now() - 3_600_000 },
  ];
  await act(async () => { updatePrefs(prefs => ({ machines: prefs.machines.map(machine => ({ ...machine, history: events })) })); });
  await openMachine();
  expect(screen.queryByText('Disconnected by this iPhone')).not.toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'History' }));
  expect(screen.getByRole('header', { name: 'History' })).toBeOnTheScreen();
  expect(screen.getByText('Disconnected by this iPhone')).toBeOnTheScreen();
  expect(screen.getAllByText('Paired')).toHaveLength(HISTORY_PAGE - 1);
  await fireEvent.press(screen.getByRole('button', { name: `Show ${HISTORY_PAGE} older` }));
  expect(screen.getAllByText('Paired')).toHaveLength(2 * HISTORY_PAGE - 1);
  expect(screen.queryByText('Access ended')).not.toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Show 5 older' }));
  expect(screen.getAllByText('Paired')).toHaveLength(2 * HISTORY_PAGE + 3);
  expect(screen.getByText('Access ended')).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: /^Show \d+ older$/ })).not.toBeOnTheScreen();
});

// Owner, 2026-10-30. Defects: History hidden for a machine with no events, or its page blank instead of naming the empty state.
test('a machine with no events keeps History, whose page says so', async () => {
  wire(); await render(<App />); await pair();
  await act(async () => { updatePrefs(prefs => ({ machines: prefs.machines.map(machine => ({ ...machine, history: [] })) })); });
  await openMachine();
  await fireEvent.press(screen.getByRole('button', { name: 'History' }));
  expect(screen.getByRole('header', { name: 'No history yet' })).toBeOnTheScreen();
});

// D15, root "Unreachable", owner policy RECONNECT_GRACE_MS. Defects: the offline banner without
// the attempt and last seen, a reconnecting machine's rows leaving Home, the banner before the
// grace ends, Retry not redialing that machine under a new grace, or the machine page showing the
// banner beside its own Retry. Ticket requests are held, so no redial can finish while the test looks.
test('a drop is a spinner banner for 10 s, then the yellow banner with the attempt and last seen on Home, Retry redials, and the machine page has its own Retry', async () => {
  const fixture = wire('demo'); await render(<App />); await pair(false);
  await pump(fixture.scheduler);
  expect(screen.queryByLabelText(BANNER)).not.toBeOnTheScreen();
  fixture.holdDials();
  const retry = jest.spyOn(hostRuntime, 'reconnectMachine');
  jest.useFakeTimers();
  await act(async () => { fixture.sockets[0].onclose?.({ code: 1006, reason: '' }); });
  await act(async () => { await jest.advanceTimersByTimeAsync(hostRuntime.CONNECTING_SHOWN_AFTER_MS); });
  expect(screen.getByLabelText('Reconnecting to demo')).toBeOnTheScreen();
  expect(screen.queryByLabelText(BANNER)).not.toBeOnTheScreen();
  await act(async () => { await jest.advanceTimersByTimeAsync(hostRuntime.RECONNECT_GRACE_MS - hostRuntime.CONNECTING_SHOWN_AFTER_MS); });
  jest.useRealTimers();
  const offline = screen.getByLabelText('demo is offline. Reconnecting · attempt 1 · last seen just now');
  expect(offline).toHaveStyle({ backgroundColor: deriveTheme(DEFAULT_APPEARANCE).needsSoft });
  expect(screen.queryByLabelText('Reconnecting to demo')).not.toBeOnTheScreen();
  expect(screen.getByRole('button', { name: /^Polish the session sidebar, / })).toBeOnTheScreen();
  await openMachines();
  expectMachineRow('demo', 'Offline', 'failed');
  await backTo('Home');
  jest.useFakeTimers();
  await fireEvent.press(within(screen.getByLabelText(/^demo is offline/)).getByRole('button', { name: 'Retry' }));
  expect(retry).toHaveBeenCalledWith('remote-env');
  expect(screen.queryByLabelText(BANNER)).not.toBeOnTheScreen();
  await act(async () => { await jest.advanceTimersByTimeAsync(hostRuntime.CONNECTING_SHOWN_AFTER_MS); });
  expect(screen.getByLabelText('Reconnecting to demo')).toBeOnTheScreen();
  await act(async () => { await jest.advanceTimersByTimeAsync(hostRuntime.RECONNECT_GRACE_MS - hostRuntime.CONNECTING_SHOWN_AFTER_MS); });
  jest.useRealTimers();
  await openMachine();
  expect(screen.getByLabelText(/^Status Offline · last seen /)).toBeOnTheScreen();
  expect(screen.queryByLabelText(BANNER)).not.toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Retry' }));
  expect(retry).toHaveBeenCalledTimes(2);
  expect(retry).toHaveBeenLastCalledWith('remote-env');
});

// D75, root D26, owner 2026-10-14. Defects: a banner beside the page's own Pair again, the reset
// machine's new pairing dropped or listed beside its old entry, or Done back on a page for the
// replaced entry.
test('a reset machine says so, and Pair again replaces it with the new machine it now is', async () => {
  const fixture = wire(); await render(<App />); await pair();
  fixture.reset('reset-env');
  await openMachine();
  await act(async () => { hostRuntime.reconnectMachine('remote-env'); for (let index = 0; index < 10; index++) await Promise.resolve(); });
  expect(await screen.findByText('This machine was reset. Pair it again.')).toBeOnTheScreen();
  expect(screen.getByLabelText('Status Needs pairing')).toBeOnTheScreen();
  expect(screen.queryByLabelText(BANNER)).not.toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Pair again' }));
  expect(screen.getByRole('header', { name: 'Add a machine' })).toBeOnTheScreen();
  await pasteLink('https://host.example/pair#code=again');
  await fireEvent.press(screen.getByRole('button', { name: 'Pair' }));
  await fireEvent.press(await screen.findByRole('button', { name: 'Done' }));
  await waitFor(() => expect(savedMachines().map(machine => machine.environmentId)).toEqual(['reset-env']));
  expect(navigationRef.getCurrentRoute()).toMatchObject({ name: 'Machine', params: { machineId: 'reset-env' } });
});

/** Demo and a second machine, Gateway, each a mock that answers `backend.identity.set`. */
async function twoServed() {
  const scheduler = createManualScheduler();
  const gateway = createMockHost({ scenario: 'demo', scheduler, environmentId: 'gateway' });
  const calls: { method: string; params: unknown; env?: string }[] = [];
  const recorded = Object.create(gateway, { call: { value: ((method, params, options) => { calls.push({ method, params, env: options?.env }); return gateway.call(method, params, options); }) as typeof gateway.call } }) as typeof gateway;
  serveMachines({ [MOCK_MACHINE]: createMockHost({ scenario: 'demo', scheduler }), gateway: recorded }, { [MOCK_MACHINE]: 'Demo', gateway: 'Gateway' });
  await render(<App />);
  await settleMock(scheduler);
  // The names the machines were given before the test.
  calls.length = 0;
  return { scheduler, gateway, calls };
}
async function settleMock(scheduler: ReturnType<typeof createManualScheduler>) {
  await act(async () => { for (let round = 0; round < 6; round++) { scheduler.advance(0); await new Promise(resolve => setTimeout(resolve, 0)); } });
}

// Root D30, R03. Defects: a rename written to another machine or kept on this phone, the list not
// following what the machine says back, an icon pick that also writes a name, or icons outside the
// shared picker grid's square cells.
test('renaming writes to that machine and the list updates from backend.status', async () => {
  const { scheduler, calls } = await twoServed();
  await act(async () => { (navigationRef.navigate as (name: string, params: object) => void)('Machine', { machineId: 'gateway' }); });
  await settleMock(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Name' }));
  await sheetFrames();
  await fireEvent.changeText(screen.getByLabelText('Machine name'), 'Build box');
  await fireEvent.press(screen.getByRole('button', { name: 'Save' }));
  await settleMock(scheduler);
  expect(calls.filter(call => call.method === 'backend.identity.set')).toEqual([{ method: 'backend.identity.set', params: { name: 'Build box' }, env: 'gateway' }]);
  expect(screen.getByRole('header', { name: 'Build box' })).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Icon' }));
  await sheetFrames();
  expect(screen.getByRole('radio', { name: 'cloud' })).toHaveStyle({ flex: 1, aspectRatio: 1 });
  await fireEvent.press(screen.getByRole('radio', { name: 'cloud' }));
  await settleMock(scheduler);
  expect(calls.filter(call => call.method === 'backend.identity.set').map(call => call.params)).toEqual([{ name: 'Build box' }, { icon: 'cloud' }]);
  await backTo('Home');
  await openMachines();
  expect(within(screen.getByRole('button', { name: 'Build box' })).getByText('Build box')).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Gateway' })).not.toBeOnTheScreen();
});

// Root D30, R13. Defect: an icon id this phone does not know (from a newer app) crashes or draws nothing.
test('an unknown icon id renders the default', async () => {
  serveMachines({ gateway: createMockHost({ scenario: 'empty', scheduler: createManualScheduler() }) }, { gateway: 'Gateway' });
  updatePrefs(prefs => ({ machines: prefs.machines.map(machine => ({ ...machine, icon: 'teapot' })) }));
  const { result } = await renderHook(() => useMachineIcon('gateway'));
  expect(result.current).toBe(defaultMachineIcon('paired'));
  await act(async () => { updatePrefs(prefs => ({ machines: prefs.machines.map(machine => ({ ...machine, icon: 'cloud' })) })); });
  expect(result.current).toBe('cloud');
});

// Part 3 I-D4 ("retryable"). Defect: a disconnect left `disconnecting` by a failed token delete shows
// as Disconnected with Connect, so it can't be finished from the page and the token stays saved.
test('a stuck disconnect offers Disconnect again on the machine page and finishes', async () => {
  const { scheduler } = await twoServed();
  const secure = new Map([['minicode.machineToken.v1.gateway', JSON.stringify({ deviceId: 'phone-gateway', deviceToken: 'token-gateway' })]]);
  jest.mocked(SecureStore.deleteItemAsync).mockImplementation(async key => { secure.delete(key); });
  await act(async () => { updatePrefs(prefs => ({ machines: prefs.machines.map(machine => machine.environmentId === 'gateway' ? { ...machine, state: 'disconnecting' as const } : machine) })); });
  await act(async () => { (navigationRef.navigate as (name: string, params: object) => void)('Machine', { machineId: 'gateway' }); });
  await settleMock(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Disconnect' }));
  await sheetFrames();
  await fireEvent.press(screen.getAllByRole('button', { name: 'Disconnect' }).at(-1)!);
  await settleMock(scheduler);
  expect(savedMachines().find(machine => machine.environmentId === 'gateway')?.state).toBe('disconnected');
  expect(secure.has('minicode.machineToken.v1.gateway')).toBe(false);
});
