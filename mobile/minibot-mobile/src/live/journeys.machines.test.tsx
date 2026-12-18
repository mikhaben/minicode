import { act, fireEvent, render } from '@testing-library/react-native';
import { createMockHost, createManualScheduler } from '@minicode/host/mock';
import type { MachineAccess } from '@minicode/client';
import { createLiveRuntime } from '../app/source';
import { LiveApp } from './LiveApp';
import { File } from 'expo-file-system';
import { settleSheets } from '@minicode/modals/testing';
import { createRouter } from '@minicode/host/router';
import * as Clipboard from 'expo-clipboard';
import { fixture, machineSnapshot, navigationSettled, settings, sheetOpened } from './journeys.fixture';

beforeEach(() => { jest.useFakeTimers(); jest.clearAllMocks(); });
afterEach(() => { jest.useRealTimers(); jest.restoreAllMocks(); });

test('with two machines the header chooser switches homes; drafts stay per machine and an offline machine cannot send to the online one', async () => {
  const scheduler = createManualScheduler(), a = createMockHost({ scenario: 'agents', environmentId: 'a', scheduler, app: 'minibot' }), b = createMockHost({ scenario: 'agents', environmentId: 'b', scheduler, app: 'minibot' });
  scheduler.advance(0);
  const homes: Record<'a' | 'b', string> = { a: '', b: '' };
  for (const [id, host] of [['a', a], ['b', b]] as const) {
    homes[id] = (await host.call('minibot.home.ensure', { harness: 'claude', model: 'claude:opus-5-5', runtimeMode: 'supervised' })).sessionId;
    await host.call('minibot.profile.update', { name: id === 'a' ? 'Atlas' : 'Bolt', onboarded: true });
  }
  const router = createRouter({ peerOffline: 'queue' }); router.addPeer('a', a); router.addPeer('b', b);
  const hosts = { a, b }, machines: MachineAccess = {
    status: id => hosts[id as 'a' | 'b'].status,
    subscribeStatus: (id, fn) => hosts[id as 'a' | 'b'].onStatus(fn),
    subscribe: (topic, params, handlers, env, options) => router.subscribe(topic, params, handlers, { ...options, env }),
  };
  const machineList = { machines: [...machineSnapshot.machines, { ...machineSnapshot.machines[0], environmentId: 'b', name: 'Second Mac' }], unsaved: false };
  const saved: (string | null)[] = [];
  const runtime = createLiveRuntime({ host: router, machines, preference: { read: async () => 'a', write: async value => { saved.push(value); } }, machineList: { getSnapshot: () => machineList, subscribe: () => () => {} },
    pair: async () => {}, retryPairing: async () => {}, reconnect() {}, disconnect: async () => {}, dispose() { router.removePeer('a'); router.removePeer('b'); }, cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} } });
  const view = await render(<LiveApp runtime={runtime} />);
  async function flush() { await act(async () => { scheduler.advance(0); await Promise.resolve(); scheduler.advance(0); }); }
  await flush(); await flush();
  expect(view.getByRole('button', { name: 'Settings' })).toHaveTextContent(/^Atlas/);
  await fireEvent.changeText(view.getByLabelText('Message Atlas'), 'Draft on A');
  jest.mocked(File).mockImplementation(() => ({ size: 3, open: () => ({ offset: 0, readBytes: () => new Uint8Array([1, 2, 3]), close() {} }) }) as unknown as File);
  const actualA = a.call.bind(a); let releaseUpload!: () => void;
  const uploaded = new Promise<void>(resolve => { releaseUpload = resolve; });
  const aCalls = jest.spyOn(a, 'call').mockImplementation((async (method, params, options) => {
    if (method === 'blobs.upload') await uploaded;
    return actualA(method, params, options);
  }) as typeof a.call);
  await act(async () => runtime.drafts.add({ environmentId: 'a', sessionId: homes.a }, [{ uri: 'synthetic:captured', name: 'captured.txt', mimeType: 'text/plain', size: 3 }]));
  await act(async () => a.simulateReconnect());
  const bCalls = jest.spyOn(b, 'call');
  expect(view.getByRole('button', { name: 'Send' })).toBeDisabled();
  await fireEvent.press(view.getByRole('button', { name: 'Send' }));
  expect(bCalls).not.toHaveBeenCalled();
  async function choose(name: string) {
    await fireEvent.press(view.getByRole('button', { name: /^Machine:/ })); await sheetOpened();
    await fireEvent.press(view.getByRole('radio', { name })); await act(async () => settleSheets()); await flush(); await flush();
  }
  await choose('Second Mac');
  expect(saved).toEqual(['b']);
  expect(view.getByRole('button', { name: 'Machine: Second Mac' })).toBeOnTheScreen();
  expect(view.getByRole('button', { name: 'Settings' })).toHaveTextContent(/^Bolt/);
  expect(view.getByLabelText('Message Bolt')).toHaveDisplayValue('');
  await fireEvent.changeText(view.getByLabelText('Message Bolt'), 'Message on B');
  await fireEvent.press(view.getByRole('button', { name: 'Send' })); await flush();
  expect(bCalls).toHaveBeenCalledWith('sessions.send', expect.objectContaining({ sessionId: homes.b, text: 'Message on B' }), expect.objectContaining({ env: 'b' }));
  expect(bCalls.mock.calls.find(([method]) => method === 'sessions.send')?.[1]).toMatchObject({ attachments: [] });
  await act(async () => { releaseUpload(); await uploaded; }); await flush();
  expect(aCalls).toHaveBeenCalledWith('blobs.upload', expect.objectContaining({ name: 'captured.txt' }), expect.objectContaining({ env: 'a' }));
  await choose('Synthetic Mac');
  expect(view.getByLabelText('Message Atlas')).toHaveDisplayValue('Draft on A');
  expect(view.getByRole('button', { name: 'Remove captured.txt' })).toBeOnTheScreen();
  expect(runtime.drafts.read({ environmentId: 'a', sessionId: homes.a }).files).toEqual([expect.objectContaining({ state: 'ready', file: expect.objectContaining({ name: 'captured.txt' }) })]);
  // Review L4: the chooser lists the name a machine gives itself now, not the one saved at pairing.
  await act(async () => { await b.call('backend.identity.set', { name: 'Studio', icon: 'rocket' }); }); await flush();
  await fireEvent.press(view.getByRole('button', { name: /^Machine:/ })); await sheetOpened(); await flush();
  expect(view.getByRole('radio', { name: 'Studio' })).toBeOnTheScreen();
  expect(view.queryByRole('radio', { name: 'Second Mac' })).toBeNull();
  await view.unmount();
});

// Owner, 2026-10-30: Add a machine is its own page, as on Minicode. Defects: the form stays inline on Machines, the scanner opens by itself, Continue is live for text that is no link, or a link pairs before its address is confirmed.
test('Add a machine opens a page; QR cancellation spends no link; a pasted link waits for address confirmation and shows a refused exchange', async () => {
  jest.useFakeTimers();
  const f = await fixture(), pair = jest.spyOn(f.runtime, 'pair').mockRejectedValueOnce(new Error('Synthetic code expired'));
  await settings(f, 'Machines');
  expect(f.view.queryByLabelText('Pairing link')).not.toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('button', { name: 'Add a machine' })); await act(async () => jest.advanceTimersByTime(250));
  expect(f.view.queryByLabelText('Host QR scanner')).not.toBeOnTheScreen();
  expect(f.view.getByRole('button', { name: 'Continue' })).toBeDisabled();
  await fireEvent.changeText(f.view.getByLabelText('Pairing link'), 'not a link');
  expect(f.view.getByRole('button', { name: 'Continue' })).toBeDisabled();
  await fireEvent(f.view.getByLabelText('Pairing link'), 'submitEditing');
  expect(f.view.getByRole('alert')).toHaveTextContent('Enter a valid host pairing link');
  await fireEvent.press(f.view.getByRole('button', { name: 'Scan QR code' })); await act(async () => jest.advanceTimersByTime(40)); await act(async () => settleSheets());
  expect(f.view.getByLabelText('Host QR scanner')).toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('button', { name: 'Cancel' })); await act(async () => settleSheets());
  expect(pair).not.toHaveBeenCalled();
  jest.mocked(Clipboard.getStringAsync).mockResolvedValueOnce('https://synthetic.test/pair#code=synthetic');
  await fireEvent.press(f.view.getByRole('button', { name: 'Paste' })); await act(async () => jest.advanceTimersByTime(0));
  await fireEvent.press(f.view.getByRole('button', { name: 'Continue' })); await act(async () => jest.advanceTimersByTime(250));
  expect(f.view.getByText('https://synthetic.test')).toBeOnTheScreen(); expect(pair).not.toHaveBeenCalled();
  await fireEvent.press(f.view.getByRole('button', { name: 'Pair' })); await act(async () => jest.advanceTimersByTime(250));
  expect(pair).toHaveBeenCalledWith('https://synthetic.test/pair#code=synthetic');
  expect(f.view.getByRole('alert')).toHaveTextContent('Synthetic code expired');
  await f.view.unmount();
});

test('an initial machine-storage error exposes the native reload action', async () => {
  jest.useFakeTimers();
  const f = await fixture(), state = { machines: [], unsaved: false, error: 'Synthetic storage locked' };
  const reload = jest.fn(async () => {});
  Object.assign(f.runtime, { machineList: { getSnapshot: () => state, subscribe: () => () => {} }, reload });
  await settings(f, 'Machines');
  expect(f.view.getByRole('alert')).toHaveTextContent('Synthetic storage locked');
  await fireEvent.press(f.view.getByRole('button', { name: 'Retry loading machines' }));
  expect(reload).toHaveBeenCalledTimes(1);
  await f.view.unmount();
});

test('a successful token-save retry clears the pairing error and closes live sheets through their own registry', async () => {
  jest.useFakeTimers();
  const f = await fixture();
  let state: import('../app/source').MachineList = { machines: [], unsaved: false };
  const listeners = new Set<() => void>();
  Object.assign(f.runtime, {
    machineList: { getSnapshot: () => state, subscribe(fn: () => void) { listeners.add(fn); return () => listeners.delete(fn); } },
    pair: async () => { state = { ...state, unsaved: true }; for (const fn of listeners) fn(); throw new Error('Synthetic storage locked'); },
    retryPairing: async () => { state = { machines: machineSnapshot.machines, unsaved: false }; for (const fn of listeners) fn(); },
  });
  await settings(f, 'Machines');
  await fireEvent.press(f.view.getByRole('button', { name: 'Add a machine' })); await act(async () => jest.advanceTimersByTime(250));
  await fireEvent.press(f.view.getByRole('button', { name: 'Scan QR code' })); await act(async () => jest.advanceTimersByTime(40)); await act(async () => settleSheets());
  await fireEvent.press(f.view.getByRole('button', { name: 'Close' })); await act(async () => settleSheets());
  expect(f.view.queryByLabelText('Host QR scanner')).not.toBeOnTheScreen();
  await fireEvent.changeText(f.view.getByLabelText('Pairing link'), 'https://synthetic.test/pair#code=synthetic');
  await fireEvent.press(f.view.getByRole('button', { name: 'Continue' })); await act(async () => jest.advanceTimersByTime(250));
  await fireEvent.press(f.view.getByRole('button', { name: 'Pair' })); await act(async () => jest.advanceTimersByTime(250)); await f.flush();
  expect(f.view.getByRole('alert')).toHaveTextContent('Synthetic storage locked');
  await fireEvent.press(f.view.getByRole('button', { name: 'Retry saving machine' })); await f.flush();
  expect(f.view.queryByRole('alert')).not.toBeOnTheScreen();
  await f.view.unmount();
});
// Defects: the Name or Icon row writes the other field too, or this phone's own name saves nowhere but one machine and hides the machines it missed.
test('the machine Name and Icon rows each save one field, and This iPhone saves here and lists the machines it missed', async () => {
  (globalThis as { __APP_RELEASE__?: unknown }).__APP_RELEASE__ = { version: '0.1.0', stamp: { committedAt: 1, commit: '5d0e7b2c9a1f', dirty: false } };
  let device = { name: 'Mini iPhone', updatedAt: 1 };
  const save = jest.fn(async (change: { name?: string }) => { device = { ...device, ...change }; return [{ environmentId: 'b', name: 'Studio', message: "didn't answer" }]; });
  const f = await fixture('agents', { watch: true, deviceId: 'this-phone', identity: { read: () => device, save, subscribe: () => () => {} } });
  await settings(f, 'Machines');
  await fireEvent.press(f.view.getByRole('button', { name: 'Open Synthetic Mac' })); await navigationSettled(); await f.flush();
  await fireEvent.press(f.view.getByRole('button', { name: 'Name' })); await sheetOpened();
  await fireEvent.changeText(f.view.getByLabelText('Machine name'), 'Kitchen Mac');
  await fireEvent.press(f.view.getByRole('button', { name: 'Save' })); await f.flush();
  expect(f.calls!).toHaveBeenCalledWith('backend.identity.set', { name: 'Kitchen Mac' }, expect.objectContaining({ env: 'a' }));
  await sheetOpened();
  await fireEvent.press(f.view.getByRole('button', { name: 'Icon' })); await sheetOpened();
  await fireEvent.press(f.view.getByRole('radio', { name: 'Home' })); await f.flush();
  expect(f.calls!).toHaveBeenCalledWith('backend.identity.set', { icon: 'home' }, expect.objectContaining({ env: 'a' }));
  await sheetOpened();
  // The header's icon opens the same picker.
  await fireEvent.press(f.view.getByRole('button', { name: 'Change icon' })); await sheetOpened();
  expect(f.view.getByRole('radio', { name: 'Home' })).toBeChecked();
  await fireEvent.press(f.view.getByRole('radio', { name: 'Home' })); await sheetOpened();
  // Back to Machines: its first group is this phone.
  let page = f.view.getByRole('button', { name: 'Disconnect' });
  while (!page.props.onAccessibilityEscape) page = page.parent!;
  await fireEvent(page, 'accessibilityEscape'); await navigationSettled();
  await fireEvent.press(f.view.getByRole('button', { name: 'Mini iPhone' })); await navigationSettled();
  await fireEvent.press(f.view.getByRole('button', { name: 'Name' })); await sheetOpened();
  expect(f.view.getByDisplayValue('Mini iPhone')).toBeOnTheScreen();
  await fireEvent.changeText(f.view.getByLabelText('iPhone name'), 'Robin iPhone');
  await fireEvent.press(f.view.getByRole('button', { name: 'Save' })); await f.flush();
  expect(save).toHaveBeenCalledWith({ name: 'Robin iPhone' });
  expect(f.calls!.mock.calls.filter(([method]) => method === 'auth.devices.update')).toEqual([]);
  // A machine that missed the change is listed on the page; the save itself went through, so the sheet closes.
  await sheetOpened();
  expect(f.view.getByText("Not updated on Studio: didn't answer")).toBeOnTheScreen();
  expect(f.view.queryByDisplayValue('Robin iPhone')).toBeNull();
  // Defect: the phone doesn't say which build of the app is running.
  expect(f.view.getByText('0.1.0 · 5d0e7b2')).toBeOnTheScreen();
  delete (globalThis as { __APP_RELEASE__?: unknown }).__APP_RELEASE__;
  await f.view.unmount();
});
// Defect: This iPhone stays on Settings as well as Machines.
test('Settings no longer lists this phone', async () => {
  const f = await fixture('agents', { identity: { read: () => ({ name: 'Mini iPhone', updatedAt: 1 }), save: async () => [], subscribe: () => () => {} } });
  await fireEvent.press(f.view.getByRole('button', { name: 'Settings' })); await navigationSettled();
  expect(f.view.queryByRole('button', { name: 'This iPhone' })).toBeNull();
  expect(f.view.queryByRole('button', { name: 'Mini iPhone' })).toBeNull();
  await f.view.unmount();
});

// Defect: a machine that unpaired this phone offers only Disconnect, so getting it back means hunting for Add machine.
// Defects: Connect again spends a scan unasked, or a link for another machine displaces this phone there.
test('a disconnected machine offers Connect again, whose page scans on request and refuses a link for another machine', async () => {
  jest.useFakeTimers();
  const f = await fixture('agents', { watch: true }), pair = jest.spyOn(f.runtime, 'pair');
  const state = { machines: [{ ...machineSnapshot.machines[0], state: 'disconnected' as const }], unsaved: false };
  Object.assign(f.runtime, { machineList: { getSnapshot: () => state, subscribe: () => () => {} } });
  await settings(f, 'Machines');
  await fireEvent.press(f.view.getByRole('button', { name: 'Open Synthetic Mac' })); await navigationSettled(); await f.flush();
  expect(f.view.queryByRole('button', { name: 'Disconnect' })).toBeNull();
  await fireEvent.press(f.view.getByRole('button', { name: 'Connect again' })); await navigationSettled();
  expect(f.view.queryByLabelText('Host QR scanner')).not.toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('button', { name: 'Scan QR code' })); await sheetOpened();
  expect(f.view.getByLabelText('Host QR scanner')).toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('button', { name: 'Cancel' })); await sheetOpened();
  await fireEvent.changeText(f.view.getByLabelText('Pairing link'), 'https://another.test/pair#code=synthetic');
  await fireEvent.press(f.view.getByRole('button', { name: 'Continue' }));
  expect(f.view.getByRole('alert')).toHaveTextContent('This pairing link is for another machine, not Synthetic Mac');
  expect(pair).not.toHaveBeenCalled();
  await f.view.unmount();
});
