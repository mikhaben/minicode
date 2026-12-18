import 'expo';
import '../app/runtime';
import { createElement, useState } from 'react';
import { act, fireEvent, render, renderHook, screen, waitFor } from '@testing-library/react-native';
import { host, type Subscription } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import * as Clipboard from 'expo-clipboard';
import * as Crypto from 'expo-crypto';
import * as SecureStore from 'expo-secure-store';
import { StackActions } from '@react-navigation/native';
import { AppState } from 'react-native';
import App from '../../App';
import { navigationRef } from '../app/AppNavigator';
import { addNetworkStateListener } from 'expo-network';
import { closeHostRuntime, machineConnection, setMachines, startHostRuntime } from '../app/hostRuntime';
import { PairScreen, type PairingState } from '../screens/PairScreen';
import { MotionProvider } from '../motion/MotionProvider';
import { fakeFileSystem } from '../testing/fakeFileSystem';
import { ClientCommands, draftKey } from './commands';
import { deviceKey, disconnectMachine, loadMachineTokens, machineCredentials, machineUnpaired, peekMachineCredentials, savedMachines, savePairing, trackPairing, watchCredentials, type SavedMachine } from './machineList';
import { useMachines } from './machines';
import { loadPrefsSync, updatePrefs } from './prefs';
import { machineCaches } from './clientRuntime';

/**
 * Paired machines behind fake pairing HTTP and fake WebSockets, each served by its own mock host
 * (`https://<env>.test`, environment `<env>`), with SecureStore in memory. `answerAs` serves a host
 * as another environment, as a reset machine does; methods in `hold` never get a reply; `revoke` holds the revoke reply or
 * answers it and then ends the socket with `bye revoked`, as the daemon does.
 */
function fakeMachines(scenario: 'empty' | 'demo' = 'empty', options: { answerAs?: Record<string, string>; hold?: string[]; revoke?: 'hold' | 'bye' } = {}) {
  const secure = new Map<string, string>();
  jest.mocked(SecureStore.getItemAsync).mockImplementation(async key => secure.get(key) ?? null);
  jest.mocked(SecureStore.setItemAsync).mockImplementation(async (key, value) => { secure.set(key, value); });
  jest.mocked(SecureStore.deleteItemAsync).mockImplementation(async key => { secure.delete(key); });
  const scheduler = createManualScheduler();
  const remotes = new Map<string, ReturnType<typeof createMockHost>>();
  const remote = (env: string) => {
    let found = remotes.get(env);
    if (!found) { found = createMockHost({ scenario, environmentId: options.answerAs?.[env] ?? env, scheduler }); remotes.set(env, found); scheduler.advance(0); }
    return found;
  };
  const pairBodies: { env: string; body: { code: string; device: { name: string; kind: string; key?: string } } }[] = [];
  const subscriptions: { env: string; topic: string }[] = [];
  const requests: { env: string; method: string; commandId?: string }[] = [];
  const sockets: Socket[] = [];
  let pairs = 0;
  let tokenUpgradesRefused = false;
  globalThis.fetch = jest.fn(async (url: string, init: { body?: string }) => {
    const env = new URL(url).hostname.replace(/\.test$/, '');
    if (url.endsWith('/auth/pair')) {
      pairBodies.push({ env, body: JSON.parse(init.body!) });
      const deviceId = `phone-${++pairs}`;
      return { status: 200, json: async () => ({ deviceId, deviceToken: `token-${deviceId}`, environmentId: options.answerAs?.[env] ?? env }) };
    }
    return { status: 200, json: async () => ({ ticket: 'ticket' }) };
  }) as unknown as typeof fetch;
  class Socket {
    binaryType = 'arraybuffer' as const; readyState = 1;
    onopen: (() => void) | null = null; onmessage: ((event: { data: string }) => void) | null = null;
    onclose: ((event: { code: number; reason: string }) => void) | null = null; onerror: (() => void) | null = null;
    served = new Map<number, Subscription>();
    readonly env: string;
    constructor(url: string, _protocols?: string[], options?: { headers?: Record<string, string> }) {
      this.env = new URL(url.replace(/^wss?:/, 'https:')).hostname.replace(/\.test$/, ''); sockets.push(this);
      if (tokenUpgradesRefused && options?.headers?.Authorization) queueMicrotask(() => { this.readyState = 3; this.onerror?.(); this.onclose?.({ code: 1006, reason: '' }); });
      else queueMicrotask(() => this.onopen?.());
    }
    frame(value: unknown) { this.onmessage?.({ data: JSON.stringify(value) }); }
    send(data: string) {
      const frame = JSON.parse(data);
      const mock = remote(this.env);
      if (frame.t === 'hello' && mock.status.kind === 'open') this.frame({ t: 'welcome', ...mock.status.welcome });
      if (frame.t === 'sub') {
        subscriptions.push({ env: this.env, topic: frame.topic });
        this.served.set(frame.id, mock.subscribe(frame.topic, frame.params, {
          snapshot: (value, cursor) => this.frame({ t: 'snap', id: frame.id, data: value, cursor }),
          event: (value, cursor) => this.frame({ t: 'evt', id: frame.id, data: value, cursor }),
        }));
      }
      if (frame.t === 'req') {
        requests.push({ env: this.env, method: frame.method, ...(frame.commandId ? { commandId: frame.commandId } : {}) });
        if (options.hold?.includes(frame.method)) return;
        if (frame.method === 'auth.devices.revoke') {
          if (options.revoke === 'hold') return;
          this.frame({ t: 'res', id: frame.id, ok: {} });
          this.frame({ t: 'bye', reason: 'revoked', message: 'This device was revoked', supported: [1] });
          return;
        }
        void mock.call(frame.method, frame.params, { commandId: frame.commandId }).then(
          ok => this.frame({ t: 'res', id: frame.id, ok }),
          error => this.frame({ t: 'res', id: frame.id, err: error.wire ?? { code: 'internal', message: String(error.message), retryable: false, uncertain: false } }),
        );
      }
    }
    close() { this.readyState = 3; for (const served of this.served.values()) served.close(); this.served.clear(); }
    drop() { this.readyState = 3; this.onclose?.({ code: 1006, reason: 'dropped' }); }
  }
  globalThis.WebSocket = Socket as unknown as typeof WebSocket;
  return { secure, pairBodies, subscriptions, requests, sockets, scheduler, refuseTokenUpgrades: () => { tokenUpgradesRefused = true; } };
}
/** Lets fetches, sockets and the mock hosts answer. */
async function settle(scheduler: ReturnType<typeof createManualScheduler>) {
  await act(async () => {
    for (let round = 0; round < 12; round++) { scheduler.advance(0); await new Promise(resolve => setTimeout(resolve, 0)); }
  });
}
function PairFixture() {
  const [state, setState] = useState<PairingState>({ pending: false });
  return createElement(MotionProvider, null, createElement(PairScreen, { client: nothing, focused: true, recovery: { state, setState }, onDone() {} }));
}
/** Pairs `env` from Add a machine; `name` is what the page then calls it. */
async function pairThroughPage(env: string, name = `${env}.test`) {
  const view = await render(createElement(PairFixture));
  jest.mocked(Clipboard.getStringAsync).mockResolvedValueOnce(`https://${env}.test/pair#code=abc`);
  await fireEvent.press(screen.getByRole('button', { name: 'Paste' }));
  await fireEvent.press(screen.getByRole('button', { name: 'Continue' }));
  await fireEvent.press(screen.getByRole('button', { name: 'Pair' }));
  expect(await screen.findByText(`Paired with ${name}`)).toBeOnTheScreen();
  await view.unmount();
}

/** A work store without drafts, operations or commands. */
const nothing = { machineWork: () => ({ drafts: 0, pending: 0, uncertain: 0, queued: 0 }), forgetMachine() {} };
const originalFetch = globalThis.fetch;
const originalSocket = globalThis.WebSocket;
beforeEach(() => { fakeFileSystem.reset(); loadPrefsSync(); updatePrefs({ undoSend: false }); });
const cleanups: (() => void)[] = [];
afterEach(() => { for (const cleanup of cleanups.splice(0)) cleanup(); closeHostRuntime(); globalThis.fetch = originalFetch; globalThis.WebSocket = originalSocket; jest.clearAllMocks(); });

// Root D21. Defect: the machine list merges a paired machine's own SSH machines (its `machines`
// topic, which the Demo world fills), so the phone lists machines it can only reach through another.
test("a paired machine's SSH machines are never listed", async () => {
  const fixture = fakeMachines('demo');
  startHostRuntime();
  await loadMachineTokens();
  const stop = watchCredentials(setMachines);
  cleanups.push(stop);
  // Connected, the machine names itself.
  await pairThroughPage('atlas', 'demo');
  const machines = await renderHook(() => useMachines());
  await settle(fixture.scheduler);
  expect(machines.result.current.map(machine => [machine.environmentId, machine.via, machine.state])).toEqual([['atlas', 'paired', 'connected']]);
  expect(machines.result.current[0].hostName).toBeDefined();
  expect(fixture.subscriptions.filter(subscription => subscription.topic === 'machines')).toEqual([]);
  stop();
});

// Widget background refresh: a launch iOS makes in the background, often on a locked phone whose
// Keychain refuses the token. Defects: the refused read ends the pairing as a missing token does at
// a normal launch, or reads as complete so the widgets show the machine offline.
test('a background read of a locked Keychain changes nothing and reads as incomplete', async () => {
  fakeMachines();
  startHostRuntime();
  await loadMachineTokens();
  cleanups.push(watchCredentials(setMachines));
  await pairThroughPage('atlas', 'demo');
  expect((await peekMachineCredentials()).credentials.map(credential => credential.environmentId)).toEqual(['atlas']);
  jest.mocked(SecureStore.getItemAsync).mockRejectedValue(new Error('User interaction is not allowed.'));
  expect(await peekMachineCredentials()).toEqual({ credentials: [], complete: false });
  expect(savedMachines().map(machine => [machine.environmentId, machine.state])).toEqual([['atlas', 'paired']]);
});

const LOCKED_READ = "Calling the 'getValueWithKeyAsync' function has failed → Caused by: KeyChainException: User interaction is not allowed.";
function saveMachines(fixture: ReturnType<typeof fakeMachines>, machines: SavedMachine[], tokens: string[]) {
  for (const env of tokens) fixture.secure.set(`minicode.machineToken.v1.${env}`, JSON.stringify({ deviceId: `phone-${env}`, deviceToken: `token-${env}` }));
  updatePrefs({ machines });
}
const savedMachine = (environmentId: string): SavedMachine => ({ environmentId, baseUrl: `https://${environmentId}.test`, name: environmentId, state: 'paired', history: [] });
async function openMachinesPage(fixture: ReturnType<typeof fakeMachines>) {
  await render(createElement(App));
  await act(async () => { (navigationRef.navigate as (name: string, params: object) => void)('SettingsPage', { page: 'machines' }); });
  await settle(fixture.scheduler);
}
async function becomeActive(fixture: ReturnType<typeof fakeMachines>) {
  await act(async () => { for (const [, listener] of jest.mocked(AppState.addEventListener).mock.calls) (listener as (state: string) => void)('active'); });
  await settle(fixture.scheduler);
}

test('a saved-machines read the locked Keychain refuses shows no error, and the next activation reads again and connects without a restart', async () => {
  const fixture = fakeMachines();
  saveMachines(fixture, [savedMachine('atlas')], ['atlas']);
  jest.mocked(SecureStore.getItemAsync).mockRejectedValueOnce(new Error(LOCKED_READ));
  await openMachinesPage(fixture);
  expect(screen.queryByText(/Saved machines unavailable/)).not.toBeOnTheScreen();
  expect(machineConnection('atlas')).toBeUndefined();
  expect(savedMachines().map(machine => machine.state)).toEqual(['paired']);
  await becomeActive(fixture);
  expect(machineConnection('atlas')?.status.kind).toBe('open');
  expect(screen.queryByText(/Saved machines unavailable/)).not.toBeOnTheScreen();
  const reads = jest.mocked(SecureStore.getItemAsync).mock.calls.length;
  jest.mocked(SecureStore.getItemAsync).mockRejectedValue(new Error(LOCKED_READ));
  await becomeActive(fixture);
  expect(jest.mocked(SecureStore.getItemAsync).mock.calls.length).toBe(reads);
  expect(machineConnection('atlas')?.status.kind).toBe('open');
});

test('a lasting saved-machines failure keeps its text until an activation reads the machines', async () => {
  const fixture = fakeMachines();
  saveMachines(fixture, [savedMachine('atlas')], ['atlas']);
  const failure = new Error('KeyChainException: I/O error.');
  jest.mocked(SecureStore.getItemAsync).mockRejectedValueOnce(failure).mockRejectedValueOnce(failure);
  await openMachinesPage(fixture);
  expect(screen.getByText('Saved machines unavailable: KeyChainException: I/O error.')).toBeOnTheScreen();
  await becomeActive(fixture);
  expect(screen.getByText('Saved machines unavailable: KeyChainException: I/O error.')).toBeOnTheScreen();
  expect(machineConnection('atlas')).toBeUndefined();
  await becomeActive(fixture);
  expect(screen.queryByText(/Saved machines unavailable/)).not.toBeOnTheScreen();
  expect(machineConnection('atlas')?.status.kind).toBe('open');
});

test('a saved-machines read the locked Keychain refuses part-way ends no machine and publishes no credential', async () => {
  const fixture = fakeMachines();
  saveMachines(fixture, [savedMachine('zephyr'), savedMachine('atlas')], ['atlas']);
  const before = savedMachines();
  jest.mocked(SecureStore.getItemAsync).mockImplementationOnce(async key => fixture.secure.get(key) ?? null).mockRejectedValueOnce(new Error(LOCKED_READ));
  await expect(loadMachineTokens()).rejects.toThrow('User interaction is not allowed');
  expect(savedMachines()).toEqual(before);
  expect(machineCredentials()).toEqual([]);
  await loadMachineTokens();
  expect(savedMachines().map(machine => [machine.environmentId, machine.state])).toEqual([['zephyr', 'disconnected'], ['atlas', 'paired']]);
  expect(machineCredentials().map(credential => credential.environmentId)).toEqual(['atlas']);
});

// Root D07. Defect: pairing sends no device key, or a new one each time, so the machine records a
// re-paired iPhone as another device and its history restarts.
test('the device key is sent on every pairing and re-pairing', async () => {
  const fixture = fakeMachines();
  await pairThroughPage('atlas');
  await pairThroughPage('atlas');
  await pairThroughPage('borealis');
  const keys = fixture.pairBodies.map(entry => entry.body.device.key);
  expect(keys[0]).toMatch(/^[A-Za-z0-9_-]{22}$/);
  expect(keys).toEqual([keys[0], keys[0], keys[0]]);
  expect(fixture.secure.get('minicode.deviceKey.v1')).toBe(keys[0]);
  expect(savedMachines().map(machine => [machine.environmentId, machine.history.map(event => event.event)])).toEqual([['atlas', ['paired', 'paired']], ['borealis', ['paired']]]);
});

// Root D07. Defects: the key in plain base64, whose '+', '/' and '=' the backend refuses, or in
// another length than the desktop's 22 characters.
test('the device key is 16 random bytes as 22 base64url characters', async () => {
  const bytes = new Uint8Array(16).map((_, index) => [0xfb, 0xff, 0xbf][index % 3]);
  const random = jest.spyOn(Crypto, 'getRandomBytes').mockReturnValue(bytes);
  const secure = new Map<string, string>();
  const key = await deviceKey({ getItemAsync: async name => secure.get(name) ?? null, setItemAsync: async (name, value) => { secure.set(name, value); } } as Parameters<typeof deviceKey>[0]);
  expect(key).toBe('-_-_-_-_-_-_-_-_-_-_-w');
  expect(secure.get('minicode.deviceKey.v1')).toBe(key);
  random.mockRestore();
});

// Root D21, E35. Defect: a first launch still installs the Demo world, or offers it, instead of
// Home's empty state with Add a machine.
test('with no saved machine Home shows Add a machine and no mock host is configured', async () => {
  fakeMachines();
  await render(createElement(App));
  expect(await screen.findByRole('button', { name: 'Add a machine' })).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Try the demo' })).not.toBeOnTheScreen();
  expect(host.status).toMatchObject({ kind: 'failed', reason: 'no_machines' });
  await expect(host.call('projects.list', {})).rejects.toMatchObject({ wire: { reason: 'env_required' } });
  await act(async () => { await loadMachineTokens(); });
});


// Lane B (owner 2026-11-02: a machine removed or unpaired while its page is open). Defects: a page
// over a replaced machine's data stays open on an id nothing serves, or its own Machine and Monitor
// pages stay on the old entry.
test("pages over a reset machine's data close, and its own pages follow the entry that replaced it", async () => {
  fakeMachines('empty');
  updatePrefs({ machines: [{ environmentId: 'atlas', baseUrl: 'https://atlas.test', name: 'Atlas', state: 'disconnected', history: [] }] });
  await render(createElement(App));
  await waitFor(() => expect(navigationRef.isReady()).toBe(true));
  const open = [['Machine', { machineId: 'atlas' }], ['Note', { machine: 'atlas', noteId: 'n' }], ['MachineMonitor', { machineId: 'atlas' }]] as const;
  for (const [name, params] of open) await act(async () => { navigationRef.dispatch(StackActions.push(name, params)); });
  await act(async () => { await savePairing({ ...credential('atlas-3'), baseUrl: 'https://atlas.test' }, nothing); });
  const shown = navigationRef.getRootState()?.routes.map(route => {
    const params = route.params as { machineId?: string; machine?: string } | undefined;
    return [route.name, params?.machineId ?? params?.machine];
  });
  expect(shown).toEqual([['Home', undefined], ['Machine', 'atlas-3'], ['MachineMonitor', 'atlas-3']]);
});

const credential = (env: string) => ({ deviceId: `phone-${env}`, deviceToken: `token-${env}`, environmentId: env, baseUrl: `https://${env}.test`, name: `${env}.test` });
const tokenKey = (env: string) => `minicode.machineToken.v1.${env}`;
/** Lets fetches, sockets and the mock hosts answer under fake timers. */
async function flush(scheduler: ReturnType<typeof createManualScheduler>) {
  for (let round = 0; round < 12; round++) { scheduler.advance(0); await jest.advanceTimersByTimeAsync(0); }
}
/** A saved, paired and open machine, as after pairing and launch. */
async function connected(fixture: ReturnType<typeof fakeMachines>, env = 'atlas') {
  startHostRuntime({ onUnpaired: (environmentId, live, deviceToken) => { void machineUnpaired(environmentId, live, deviceToken); } });
  await loadMachineTokens();
  const stop = watchCredentials(setMachines);
  cleanups.push(stop);
  await savePairing(credential(env), nothing);
  await flush(fixture.scheduler);
  expect(machineConnection(env)?.status.kind).toBe('open');
  return stop;
}
const entry = (env = 'atlas') => savedMachines().find(machine => machine.environmentId === env);
const events = (env = 'atlas') => entry(env)?.history.map(event => event.actor ? `${event.event} by ${event.actor}` : event.event);

describe('Disconnect', () => {
  beforeEach(() => { jest.useFakeTimers(); });
  afterEach(() => { jest.useRealTimers(); });

  // Root E19, part 3 I-D4. Defect: Disconnect waits for the revoke reply forever, or stays paired
  // when it never comes, so a lost reply leaves the machine connected with its token.
  test('a lost revoke reply still ends Disconnected', async () => {
    const fixture = fakeMachines('empty', { revoke: 'hold' });
    const stop = await connected(fixture);
    const done = disconnectMachine('atlas', nothing);
    await flush(fixture.scheduler);
    expect(entry()?.state).toBe('disconnecting');
    expect(fixture.requests.filter(request => request.method === 'auth.devices.revoke')).toEqual([{ env: 'atlas', method: 'auth.devices.revoke' }]);
    await jest.advanceTimersByTimeAsync(11_999);
    expect(entry()?.state).toBe('disconnecting');
    await jest.advanceTimersByTimeAsync(1);
    await expect(done).resolves.toEqual({ kind: 'disconnected' });
    expect(entry()?.state).toBe('disconnected');
    expect(events()).toEqual(['disconnected by this', 'paired']);
    expect(fixture.secure.has(tokenKey('atlas'))).toBe(false);
    expect(machineConnection('atlas')).toBeUndefined();
    stop();
  });

  // Root E19. Defect: the daemon's `bye revoked` after this iPhone's own revoke is read as the
  // machine ending the pairing, so the history says "Disconnected by atlas".
  test('self-revoke followed by bye revoked records this iPhone, not the machine', async () => {
    const fixture = fakeMachines('empty', { revoke: 'bye' });
    const stop = await connected(fixture);
    await expect(disconnectMachine('atlas', nothing)).resolves.toEqual({ kind: 'disconnected' });
    await flush(fixture.scheduler);
    expect(events()).toEqual(['disconnected by this', 'paired']);
    stop();
  });

  // Root E19, the other side. Defect: a live revoke by the machine and a refused ticket record the same thing.
  test('a live bye revoked records the machine, and a refused ticket records Access ended', async () => {
    const fixture = fakeMachines();
    const stop = await connected(fixture);
    fixture.sockets.at(-1)!.frame({ t: 'bye', reason: 'revoked', message: 'This device was revoked', supported: [1] });
    await flush(fixture.scheduler);
    expect(entry()?.state).toBe('disconnected');
    expect(events()).toEqual(['disconnected by machine', 'paired']);
    expect(fixture.secure.has(tokenKey('atlas'))).toBe(false);
    await savePairing(credential('borealis'), nothing);
    await flush(fixture.scheduler);
    jest.mocked(globalThis.fetch).mockImplementation(async () => ({ status: 401, json: async () => ({ reason: 'invalid_device_token' }) }) as never);
    fixture.refuseTokenUpgrades();
    const dialed = fixture.sockets.length;
    fixture.sockets.at(-1)!.drop();
    await jest.advanceTimersByTimeAsync(1_000);
    await flush(fixture.scheduler);
    expect(fixture.sockets.length).toBe(dialed + 1);
    expect(jest.mocked(globalThis.fetch).mock.calls.at(-1)![0]).toBe('https://borealis.test/auth/ticket');
    expect(events('borealis')).toEqual(['accessEnded', 'paired']);
    stop();
  });

  // Defect: a 401 without the daemon's token refusal, as a TLS-intercepting proxy answers, read as
  // the machine ending the pairing, so the iPhone deleted its token and marked the entry disconnected.
  test('a ticket 401 without the daemon\'s refusal keeps the token and the entry, and retries', async () => {
    const fixture = fakeMachines();
    const stop = await connected(fixture);
    jest.mocked(globalThis.fetch).mockImplementation(async () => ({ status: 401, json: async () => { throw new Error('HTML response'); } }) as never);
    fixture.refuseTokenUpgrades();
    fixture.sockets.at(-1)!.drop();
    await jest.advanceTimersByTimeAsync(1_000);
    await flush(fixture.scheduler);
    expect(entry()?.state).toBe('paired');
    expect(events()).toEqual(['paired']);
    expect(fixture.secure.has(tokenKey('atlas'))).toBe(true);
    expect(machineConnection('atlas')?.status).toMatchObject({ kind: 'reconnecting', lastError: { message: 'Host request failed (HTTP 401)' } });
    stop();
  });

  // Root D07, E20 (backend B3.1). Defects: re-pairing a machine this iPhone is connected to reads the
  // backend displacing the old connection (`bye revoked`) as the machine ending the pairing, so the
  // entry ends "Disconnected by atlas" and the new token is deleted.
  test('re-pairing a connected machine keeps the new token and the entry, and records a pairing', async () => {
    const fixture = fakeMachines();
    const stop = await connected(fixture);
    const displaced = fixture.sockets.at(-1)!;
    let reply!: () => void;
    const answered = new Promise<void>(resolve => { reply = resolve; });
    const pairing = trackPairing(answered.then(() => savePairing({ ...credential('atlas'), deviceToken: 'token-again' }, nothing)));
    displaced.frame({ t: 'bye', reason: 'revoked', message: 'This device was revoked', supported: [1] });
    await flush(fixture.scheduler);
    reply();
    await pairing;
    await flush(fixture.scheduler);
    expect(entry()?.state).toBe('paired');
    expect(events()).toEqual(['paired', 'paired']);
    expect(JSON.parse(fixture.secure.get(tokenKey('atlas'))!).deviceToken).toBe('token-again');
    expect(machineCredentials()).toEqual([expect.objectContaining({ environmentId: 'atlas', deviceToken: 'token-again' })]);
    expect(machineConnection('atlas')?.status.kind).toBe('open');
    stop();
  });

  test('a delayed old rejection cannot delete a replacement token while Retry saving waits in SecureStore', async () => {
    const fixture = fakeMachines();
    const stop = await connected(fixture);
    let release!: () => void, began!: () => void;
    const started = new Promise<void>(resolve => { began = resolve; });
    jest.mocked(SecureStore.setItemAsync).mockImplementationOnce(async (key, value) => {
      began(); await new Promise<void>(resolve => { release = resolve; }); fixture.secure.set(key, value);
    });
    const saving = savePairing({ ...credential('atlas'), deviceToken: 'new-token' }, nothing);
    await started;
    const rejection = machineUnpaired('atlas', false, 'token-atlas');
    release(); await saving; await rejection; await flush(fixture.scheduler);
    expect(JSON.parse(fixture.secure.get(tokenKey('atlas'))!).deviceToken).toBe('new-token');
    expect(entry()?.state).toBe('paired');
    expect(machineCredentials()).toEqual([expect.objectContaining({ environmentId: 'atlas', deviceToken: 'new-token' })]);
    stop();
  });

  // Part 3 I-D4. Defect: a failed token delete reverts the entry to paired, or marks it
  // disconnected with the token still saved, so Disconnect cannot be finished.
  test('a token-delete failure leaves the entry disconnecting and retryable', async () => {
    const fixture = fakeMachines('empty', { revoke: 'bye' });
    const stop = await connected(fixture);
    jest.mocked(SecureStore.deleteItemAsync).mockRejectedValueOnce(new Error('Keychain locked'));
    await expect(disconnectMachine('atlas', nothing)).rejects.toThrow('Keychain locked');
    await flush(fixture.scheduler);
    expect(entry()?.state).toBe('disconnecting');
    expect(fixture.secure.has(tokenKey('atlas'))).toBe(true);
    expect(machineCredentials()).toEqual([]);
    await expect(disconnectMachine('atlas', nothing)).resolves.toEqual({ kind: 'disconnected' });
    expect(entry()?.state).toBe('disconnected');
    expect(fixture.secure.has(tokenKey('atlas'))).toBe(false);
    expect(events()).toEqual(['disconnected by this', 'paired']);
    stop();
  });

  // Part 3 I-D4. Defect: a launch after the prefs write but before the token delete reconnects the
  // machine, or leaves it disconnecting forever; a paired entry whose token is gone keeps dialing.
  test('restart between prefs and SecureStore writes finishes the disconnect', async () => {
    const fixture = fakeMachines();
    const atlas: SavedMachine = { environmentId: 'atlas', baseUrl: 'https://atlas.test', name: 'atlas.test', state: 'disconnecting', history: [{ event: 'paired', at: 1 }] };
    const borealis: SavedMachine = { ...atlas, environmentId: 'borealis', baseUrl: 'https://borealis.test', name: 'borealis.test', state: 'paired' };
    updatePrefs({ machines: [atlas, borealis] });
    fixture.secure.set(tokenKey('atlas'), JSON.stringify({ deviceId: 'phone-atlas', deviceToken: 'token-atlas' }));
    loadPrefsSync();
    await loadMachineTokens();
    expect(fixture.secure.has(tokenKey('atlas'))).toBe(false);
    expect([entry('atlas')?.state, events('atlas')]).toEqual(['disconnected', ['disconnected by this', 'paired']]);
    expect([entry('borealis')?.state, events('borealis')]).toEqual(['disconnected', ['accessEnded', 'paired']]);
    expect(machineCredentials()).toEqual([]);
  });

  // Part 3 I-D4. Defects: one stuck disconnect whose token delete fails at launch rejects the whole
  // token load, so no other machine connects; or it can't be finished afterwards.
  test('a stuck disconnect at launch never blocks the other machines and can be finished later', async () => {
    const fixture = fakeMachines();
    const atlas: SavedMachine = { environmentId: 'atlas', baseUrl: 'https://atlas.test', name: 'atlas.test', state: 'disconnecting', history: [{ event: 'paired', at: 1 }] };
    const borealis: SavedMachine = { ...atlas, environmentId: 'borealis', baseUrl: 'https://borealis.test', name: 'borealis.test', state: 'paired' };
    updatePrefs({ machines: [atlas, borealis] });
    fixture.secure.set(tokenKey('atlas'), JSON.stringify({ deviceId: 'phone-atlas', deviceToken: 'token-atlas' }));
    fixture.secure.set(tokenKey('borealis'), JSON.stringify({ deviceId: 'phone-borealis', deviceToken: 'token-borealis' }));
    loadPrefsSync();
    jest.mocked(SecureStore.deleteItemAsync).mockRejectedValueOnce(new Error('Keychain locked'));
    await expect(loadMachineTokens()).resolves.toBeUndefined();
    expect(machineCredentials()).toEqual([expect.objectContaining({ environmentId: 'borealis' })]);
    expect(entry('atlas')?.state).toBe('disconnecting');
    expect(fixture.secure.has(tokenKey('atlas'))).toBe(true);
    await expect(disconnectMachine('atlas', nothing)).resolves.toEqual({ kind: 'disconnected' });
    expect([entry('atlas')?.state, fixture.secure.has(tokenKey('atlas'))]).toEqual(['disconnected', false]);
  });

  // Root E29. Defect: Disconnect drops a machine's unsent or uncertain commands (or its drafts)
  // without asking, or resends them on its own.
  test('an unsent pending command and an uncertain command both block Disconnect until confirmed and survive it; its drafts go', async () => {
    const fixture = fakeMachines('empty', { hold: ['sessions.send'] });
    const stop = await connected(fixture);
    const client = new ClientCommands();
    const unsubscribe = host.onOutbox(client.updateOutbox);
    void client.execute('first', 'sessions.send', { sessionId: 's', text: 'one' }, { machine: 'atlas' });
    await flush(fixture.scheduler);
    const network = jest.mocked(addNetworkStateListener).mock.calls.at(-1)![0] as (state: { isConnected?: boolean }) => void;
    network({ isConnected: false });
    fixture.sockets.at(-1)!.drop();
    await flush(fixture.scheduler);
    void client.execute('second', 'sessions.send', { sessionId: 's', text: 'two' }, { machine: 'atlas' });
    client.edit(draftKey('atlas', { sessionId: 's' }), 'three');
    await flush(fixture.scheduler);
    expect([client.getSnapshot().operations.get('first')?.kind, client.getSnapshot().operations.get('second')?.kind]).toEqual(['uncertain', 'pending']);
    await expect(disconnectMachine('atlas', client)).resolves.toEqual({ kind: 'confirm', work: { drafts: 1, pending: 1, uncertain: 1, queued: 0 } });
    expect(entry()?.state).toBe('paired');
    await expect(disconnectMachine('atlas', client, { confirmed: true })).resolves.toEqual({ kind: 'disconnected' });
    await flush(fixture.scheduler);
    const operations = client.getSnapshot().operations;
    expect([operations.get('first'), operations.get('second')]).toEqual([
      expect.objectContaining({ kind: 'uncertain', command: expect.objectContaining({ machine: 'atlas', params: { sessionId: 's', text: 'one' } }) }),
      expect.objectContaining({ kind: 'uncertain', command: expect.objectContaining({ machine: 'atlas', params: { sessionId: 's', text: 'two' } }) }),
    ]);
    expect(client.getSnapshot().drafts.has(draftKey('atlas', { sessionId: 's' }))).toBe(false);
    expect(fixture.requests.filter(request => request.method === 'sessions.send')).toHaveLength(1);
    expect(entry()?.state).toBe('disconnected');
    unsubscribe(); client.dispose(); stop();
  });
});

// Root E18, D07. Defect: Connect sends a link for another host, which displaces this iPhone on that
// machine before the other-machine refusal can fire.
test('the launch sweep deletes nothing while the machine list cannot be read, and a readable empty list still sweeps', async () => {
  const listFiles = () => fakeFileSystem.files().filter(uri => uri.includes('/lists/'));
  machineCaches.lists.write('atlas', { savedAt: 1, projects: [], lists: {} });
  machineCaches.flush();
  expect(listFiles()).toHaveLength(1);
  for (const slot of ['a', 'b']) fakeFileSystem.writeText(`${fakeFileSystem.roots.document}prefs-${slot}.json`, '{"v":1,"seq":');
  loadPrefsSync();
  await loadMachineTokens();
  expect(listFiles()).toHaveLength(1);
  updatePrefs({ machines: [] });
  loadPrefsSync();
  await loadMachineTokens();
  expect(listFiles()).toEqual([]);
});

test('Connect refuses a link for another host before any request', async () => {
  const fixture = fakeMachines();
  const atlas: SavedMachine = { environmentId: 'atlas', baseUrl: 'https://atlas.test', name: 'Atlas', state: 'disconnected', history: [{ event: 'disconnected', actor: 'this', at: 2 }, { event: 'paired', at: 1 }] };
  updatePrefs({ machines: [atlas] });
  function ConnectFixture() {
    const [state, setState] = useState<PairingState>({ pending: false });
    return createElement(MotionProvider, null, createElement(PairScreen, { machine: atlas, client: nothing, focused: true, recovery: { state, setState }, onDone() {} }));
  }
  await render(createElement(ConnectFixture));
  await fireEvent.changeText(screen.getByLabelText('Pairing link'), 'https://borealis.test/pair#code=xyz');
  await fireEvent.press(screen.getByRole('button', { name: 'Continue' }));
  expect(screen.getByText('This pairing link is for another machine, not Atlas')).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Pair' })).not.toBeOnTheScreen();
  expect(fixture.pairBodies).toEqual([]);
  expect(globalThis.fetch).not.toHaveBeenCalled();
});

// Owner 2026-10-14 ("Replace, ask on drafts"), the device reproducer. Defect: a reset machine answers
// Connect at its saved address with a new environment id, and the phone drops the token the machine
// just issued, so the machine lists this iPhone while the phone stays Disconnected.
test('Connect to a reset machine keeps the pairing and replaces its entry in place', async () => {
  const fixture = fakeMachines('empty', { answerAs: { atlas: 'atlas-2' } });
  const atlas: SavedMachine = { environmentId: 'atlas', baseUrl: 'https://atlas.test', name: 'mac-pro', icon: 'rocket', state: 'disconnected', history: [{ event: 'disconnected', actor: 'this', at: 2 }, { event: 'paired', at: 1 }] };
  const borealis: SavedMachine = { environmentId: 'borealis', baseUrl: 'https://borealis.test', name: 'Borealis', state: 'disconnected', history: [] };
  updatePrefs({ machines: [atlas, borealis] });
  startHostRuntime();
  await act(async () => { await loadMachineTokens(); });
  cleanups.push(watchCredentials(setMachines));
  function ConnectFixture() {
    const [state, setState] = useState<PairingState>({ pending: false });
    return createElement(MotionProvider, null, createElement(PairScreen, { machine: atlas, client: nothing, focused: true, recovery: { state, setState }, onDone() {} }));
  }
  await render(createElement(ConnectFixture));
  await fireEvent.changeText(screen.getByLabelText('Pairing link'), 'https://atlas.test/pair#code=abc');
  await fireEvent.press(screen.getByRole('button', { name: 'Continue' }));
  await fireEvent.press(screen.getByRole('button', { name: 'Pair' }));
  expect(await screen.findByText('Paired with demo')).toBeOnTheScreen();
  expect(savedMachines().map(machine => [machine.environmentId, machine.name, machine.icon, machine.state])).toEqual([['atlas-2', 'demo', undefined, 'paired'], ['borealis', 'Borealis', undefined, 'disconnected']]);
  expect(events('atlas-2')).toEqual(['paired', 'disconnected by this', 'paired']);
  expect(JSON.parse(fixture.secure.get(tokenKey('atlas-2'))!)).toEqual({ deviceId: 'phone-1', deviceToken: 'token-phone-1' });
  await settle(fixture.scheduler);
  expect(machineConnection('atlas-2')?.status.kind).toBe('open');
});

// Owner 2026-10-14, cases 3 and 4. Defect: Add a machine pairs a reset machine as a second row next
// to its old one, or leaves older duplicates at that address behind.
test('Add a machine at a saved address with a new environment replaces every entry there', async () => {
  fakeMachines('empty', { answerAs: { atlas: 'atlas-3' } });
  const at = (environmentId: string, name: string): SavedMachine => ({ environmentId, baseUrl: 'https://atlas.test', name, state: 'disconnected', history: [] });
  const borealis: SavedMachine = { environmentId: 'borealis', baseUrl: 'https://borealis.test', name: 'Borealis', state: 'disconnected', history: [] };
  updatePrefs({ machines: [borealis, at('atlas', 'Atlas'), at('atlas-2', 'Atlas again')] });
  await pairThroughPage('atlas');
  expect(savedMachines().map(machine => [machine.environmentId, machine.state])).toEqual([['borealis', 'disconnected'], ['atlas-3', 'paired']]);
});
