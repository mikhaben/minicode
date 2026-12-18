import 'expo';
import '../app/runtime';
import { useEffect, useState, type ComponentProps } from 'react';
import { Linking, View } from 'react-native';
import { act, fireEvent, render, screen } from '@testing-library/react-native';
import * as Clipboard from 'expo-clipboard';
import * as SecureStore from 'expo-secure-store';
import { deriveTheme, DEFAULT_APPEARANCE } from '@minicode/theme';
import { PairScreen, type PairingState } from './PairScreen';
import { savedMachines, type SavedMachine } from '../data/machineList';
import { loadPrefsSync, updatePrefs } from '../data/prefs';
import { MotionProvider } from '../motion/MotionProvider';
import { NO_CLIPBOARD_LINK } from '@minicode/host/pairing';
import { SheetsProvider } from '../sheets/SheetsHost';
import { Icon } from '../ui/Icon';
import { settleSheets } from '@minicode/modals/testing';
import { fakeFileSystem } from '../testing/fakeFileSystem';

type Permission = { granted: boolean; canAskAgain: boolean };
/** The camera permission the page starts with and what the system prompt answers. */
const mockCamera: { initial: Permission; answer: Permission; requests: number } = { initial: { granted: true, canAskAgain: true }, answer: { granted: true, canAskAgain: true }, requests: 0 };
jest.mock('expo-camera', () => {
  const { View } = jest.requireActual('react-native');
  const { useCallback, useState: useHookState } = jest.requireActual('react');
  return {
    CameraView: View,
    useCameraPermissions: () => {
      const [status, setStatus] = useHookState(mockCamera.initial);
      const request = useCallback(async () => { mockCamera.requests++; setStatus(mockCamera.answer); return mockCamera.answer; }, [setStatus]);
      return [status, request, async () => status];
    },
  };
});

const originalFetch = globalThis.fetch;
type FixtureProps = Partial<Pick<ComponentProps<typeof PairScreen>, 'focused' | 'machine' | 'client'>>;
/** A work store without drafts, operations or commands. */
const idle = { machineWork: () => ({ drafts: 0, pending: 0, uncertain: 0, queued: 0 }), forgetMachine() {} };
/** The pairing state above the route, as the last commit left it. */
const above: { state: PairingState } = { state: { pending: false } };
function PairFixture(props: FixtureProps) {
  const [state, setState] = useState<PairingState>({ pending: false });
  useEffect(() => { above.state = state; });
  return <MotionProvider><SheetsProvider><PairScreen {...props} client={props.client ?? idle} focused={props.focused ?? true} recovery={{ state, setState }} onDone={() => {}} /></SheetsProvider></MotionProvider>;
}
/** Lets the sheet present and finish opening. */
async function openedSheet() {
  await act(async () => { for (let frame = 0; frame < 3; frame++) await new Promise(resolve => setTimeout(resolve, 0)); });
  await act(async () => { settleSheets(); });
}
/** Taps Scan QR code and waits for the scanner sheet. */
async function openScanner() {
  await fireEvent.press(screen.getByRole('button', { name: 'Scan QR code' }));
  await openedSheet();
}
/** Pastes `link` from the (mocked) clipboard into the field. */
async function paste(link: string) {
  jest.mocked(Clipboard.getStringAsync).mockResolvedValueOnce(link);
  await fireEvent.press(screen.getByRole('button', { name: 'Paste' }));
}
/** Pastes `link` and continues; the page then asks to confirm its address. */
async function pasteAndContinue(link: string) {
  await paste(link);
  await fireEvent.press(screen.getByRole('button', { name: 'Continue' }));
}
const secure = new Map<string, string>();
beforeEach(() => {
  mockCamera.initial = { granted: true, canAskAgain: true }; mockCamera.answer = { granted: true, canAskAgain: true }; mockCamera.requests = 0;
  fakeFileSystem.reset(); loadPrefsSync(); secure.clear();
  jest.mocked(SecureStore.getItemAsync).mockImplementation(async key => secure.get(key) ?? null);
  jest.mocked(SecureStore.setItemAsync).mockImplementation(async (key, value) => { secure.set(key, value); });
});
afterEach(() => { globalThis.fetch = originalFetch; jest.clearAllMocks(); });
function fakePair() {
  const fetch = jest.fn(async () => ({ status: 200, json: async () => ({ deviceId: 'phone-1', deviceToken: 'token', environmentId: 'remote', hostName: 'mac-pro' }) }));
  globalThis.fetch = fetch as unknown as typeof globalThis.fetch; return fetch;
}
const machines = () => savedMachines().map(machine => [machine.environmentId, machine.state]);
const atlas: SavedMachine = { environmentId: 'atlas', baseUrl: 'https://atlas.test', name: 'Atlas', state: 'disconnected', history: [{ event: 'disconnected', actor: 'this', at: 2 }, { event: 'paired', at: 1 }] };

// Defect: a refused pairing hides the limit, or saves a machine anyway.
test('pairing limit errors show the limit and actual value without saving a machine', async () => {
  globalThis.fetch = jest.fn(async () => ({ status: 400, json: async () => ({ code: 'limit_exceeded', message: 'Device name rejected', limit: { name: 'device_name_chars', max: 64, actual: 65 } }) })) as unknown as typeof fetch;
  await render(<PairFixture />);
  await pasteAndContinue('https://host.example/pair#code=abc');
  await fireEvent.press(screen.getByRole('button', { name: 'Pair' }));
  expect(screen.getByText('Device name rejected (device_name_chars=64, asked for 65)')).toBeOnTheScreen();
  expect(machines()).toEqual([]);
});

// Defect: a scanned code pairs at once, so a code from a stranger's screen pairs without the owner reading its address.
test('pairing_waits_for_confirmation', async () => {
  const fetch = fakePair();
  await render(<PairFixture />);
  expect(screen.getByRole('header', { name: 'Add a machine' })).toBeOnTheScreen();
  await openScanner();
  await fireEvent(screen.getByLabelText('Host QR scanner'), 'barcodeScanned', { data: 'https://work.evil.example:8443/pair#code=abc' });
  expect(fetch).not.toHaveBeenCalled(); expect(machines()).toEqual([]);
  expect(screen.queryByLabelText('Host QR scanner')).not.toBeOnTheScreen();
  expect(screen.getByText('https://work.evil.example:8443')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Cancel' }));
  expect(fetch).not.toHaveBeenCalled();
  expect(screen.getByLabelText('Pairing link')).toHaveDisplayValue('https://work.evil.example:8443/pair#code=abc');
});

// Defect: the page pairs through something other than the shared client, or forgets the machine's token or entry.
test('pasting a link uses the real pairing client and saves the token and the machine', async () => {
  const fetch = fakePair();
  await render(<PairFixture />);
  await pasteAndContinue('https://host.example/pair#code=abc');
  expect(fetch).not.toHaveBeenCalled();
  await fireEvent.press(screen.getByRole('button', { name: 'Pair' }));
  expect(screen.getByText('Paired with mac-pro')).toBeOnTheScreen();
  const body = JSON.parse((fetch.mock.calls[0] as unknown as [string, { body: string }])[1].body);
  expect(body).toEqual({ code: 'abc', device: { name: 'Minicode iPhone', kind: 'mobile', app: 'minicode', key: expect.stringMatching(/^[A-Za-z0-9_-]{22}$/), updatedAt: 0 } });
  expect(savedMachines()).toEqual([expect.objectContaining({ environmentId: 'remote', baseUrl: 'https://host.example', name: 'mac-pro', state: 'paired' })]);
  expect(JSON.parse(secure.get('minicode.machineToken.v1.remote')!)).toEqual({ deviceId: 'phone-1', deviceToken: 'token' });
});

// Defect: an unreadable scan pairs, or a scanner firing twice spends the code twice.
test('invalid scans never pair; repeated valid events deliver one pairing', async () => {
  const fetch = fakePair();
  await render(<PairFixture />);
  await openScanner();
  const scan = screen.getByLabelText('Host QR scanner');
  await fireEvent(scan, 'barcodeScanned', { data: 'not a link' });
  expect(fetch).not.toHaveBeenCalled(); expect(screen.getByRole('alert')).toHaveTextContent('This QR code has no pairing link');
  const callback = scan.props.onBarcodeScanned;
  await act(async () => { callback({ data: 'https://host.example/pair#code=abc' }); callback({ data: 'https://host.example/pair#code=abc' }); });
  expect(fetch).not.toHaveBeenCalled();
  await fireEvent.press(screen.getByRole('button', { name: 'Pair' }));
  expect(fetch.mock.calls.filter(call => String((call as unknown as [string])[0]).endsWith('/auth/pair'))).toHaveLength(1);
  expect(machines()).toEqual([['remote', 'paired']]);
});

// Defect: a refused code still saves a machine.
test('a confirmed but refused exchange never saves the machine', async () => {
  globalThis.fetch = jest.fn(async () => ({ status: 401, json: async () => ({ reason: 'invalid_pairing_code' }) })) as unknown as typeof fetch;
  await render(<PairFixture />);
  await pasteAndContinue('https://work.evil.example:8443/pair#code=abc');
  await fireEvent.press(screen.getByRole('button', { name: 'Pair' }));
  expect(screen.getByText('The code was used or expired')).toBeOnTheScreen();
  expect(machines()).toEqual([]);
});

// Defect: a failed save throws the credential away, so the owner spends another pairing code.
test('failed persistence retries the saved credential instead of consuming another code', async () => {
  const fetch = fakePair();
  await render(<PairFixture />);
  await pasteAndContinue('https://host.example/pair#code=abc');
  secure.set('minicode.deviceKey.v1', '0123456789abcdef0123456789abcdef');
  jest.mocked(SecureStore.setItemAsync).mockRejectedValueOnce(new Error('Keychain locked'));
  await fireEvent.press(screen.getByRole('button', { name: 'Pair' }));
  expect(machines()).toEqual([]);
  expect(screen.getByRole('alert')).toHaveTextContent(/Keychain locked\. Retry saving/);
  await fireEvent.press(screen.getByRole('button', { name: 'Retry saving host' }));
  expect(machines()).toEqual([['remote', 'paired']]);
  expect(fetch.mock.calls.filter(call => String((call as unknown as [string])[0]).endsWith('/auth/pair'))).toHaveLength(1);
});

// Defect: a pairing that finishes after the page was left is lost.
test('a pairing that completes after leaving the page is still saved', async () => {
  let release!: () => void; const held = new Promise<void>(resolve => { release = resolve; });
  globalThis.fetch = jest.fn(async () => { await held; return { status: 200, json: async () => ({ deviceId: 'phone-1', deviceToken: 'token', environmentId: 'remote' }) }; }) as unknown as typeof fetch;
  const view = await render(<PairFixture />);
  await pasteAndContinue('https://host.example/pair#code=abc');
  await fireEvent.press(screen.getByRole('button', { name: 'Pair' }));
  await view.rerender(<PairFixture focused={false} />);
  await act(async () => { release(); await held; });
  expect(machines()).toEqual([['remote', 'paired']]);
});

// Defect: an empty clipboard sends nothing useful to the pairing client or fails silently.
test('an empty clipboard says so under the field instead of pairing', async () => {
  const fetch = fakePair();
  await render(<PairFixture />);
  await paste('');
  expect(screen.getByRole('alert')).toHaveTextContent(NO_CLIPBOARD_LINK);
  expect(screen.getByLabelText('Pairing link')).toHaveDisplayValue('');
  expect(screen.getByRole('button', { name: 'Continue' })).toBeDisabled();
  expect(fetch).not.toHaveBeenCalled();
});

// Owner 2026-10-14. Defects: Connect forgets the machine it reconnects: its name, its address, or
// the icon it chose, falling back to the default.
test('Connect shows the machine with its saved icon, name and address', async () => {
  const glyph = (node: ReturnType<typeof screen.getByTestId>) => node.queryAll(child => child.type === 'RNSVGPath').map(path => path.props.d);
  await render(<View testID="reference"><Icon name="rocket" /></View>);
  const rocket = glyph(screen.getByTestId('reference'));
  await render(<PairFixture machine={{ ...atlas, icon: 'rocket' }} />);
  expect(screen.getByRole('header', { name: 'Atlas' })).toBeOnTheScreen();
  expect(screen.getByText('https://atlas.test')).toBeOnTheScreen();
  expect(glyph(screen.getByTestId('pair-machine-icon'))).toEqual(rocket);
});

// Owner 2026-10-13. Defects: Connect shows a camera frame that does nothing, or starts the camera
// before Scan is tapped.
test('Connect opens the camera only from Scan QR code', async () => {
  await render(<PairFixture machine={atlas} />);
  await openedSheet();
  expect(screen.queryByLabelText('Host QR scanner')).not.toBeOnTheScreen();
  expect(mockCamera.requests).toBe(0);
  await openScanner();
  expect(screen.getByLabelText('Host QR scanner')).toBeOnTheScreen();
});

// Owner 2026-10-13. Defects: Continue is pressable for text that cannot pair, Paste leaves the field
// empty, or a link for another machine pastes without a word.
test('Paste fills the field, and Continue waits for a pairing link', async () => {
  await render(<PairFixture machine={atlas} />);
  const continueButton = () => screen.getByRole('button', { name: 'Continue' });
  expect(continueButton()).toBeDisabled();
  await fireEvent.changeText(screen.getByLabelText('Pairing link'), 'abc');
  expect(continueButton()).toBeDisabled();
  await fireEvent(screen.getByLabelText('Pairing link'), 'submitEditing');
  expect(screen.getByRole('alert')).toHaveTextContent('Enter a valid host pairing link');
  await paste(' https://atlas.test/pair#code=abc ');
  expect(screen.getByLabelText('Pairing link')).toHaveDisplayValue('https://atlas.test/pair#code=abc');
  expect(screen.queryByRole('alert')).not.toBeOnTheScreen();
  expect(continueButton()).toBeEnabled();
  await paste('https://borealis.test/pair#code=abc');
  expect(screen.getByRole('alert')).toHaveTextContent('This pairing link is for another machine, not Atlas');
  await fireEvent.press(continueButton());
  expect(screen.queryByRole('button', { name: 'Pair' })).not.toBeOnTheScreen();
  await paste('https://atlas.test/pair#code=def');
  await fireEvent.press(continueButton());
  expect(screen.getByRole('button', { name: 'Pair' })).toBeOnTheScreen();
});

// Owner 2026-10-13. Defect: an error stays after the field it explains changed, was cleared, or
// the page was left.
test('field errors clear on edit, on Clear and on leaving the page', async () => {
  globalThis.fetch = jest.fn(async () => ({ status: 401, json: async () => ({ reason: 'invalid_pairing_code' }) })) as unknown as typeof fetch;
  const view = await render(<PairFixture />);
  await paste('');
  await fireEvent.changeText(screen.getByLabelText('Pairing link'), 'h');
  expect(screen.queryByRole('alert')).not.toBeOnTheScreen();
  await paste('');
  expect(screen.getByRole('alert')).toHaveTextContent(NO_CLIPBOARD_LINK);
  await fireEvent(screen.getByLabelText('Pairing link'), 'focus');
  await fireEvent.press(screen.getByRole('button', { name: 'Clear' }));
  expect(screen.getByLabelText('Pairing link')).toHaveDisplayValue('');
  expect(screen.queryByRole('alert')).not.toBeOnTheScreen();
  await fireEvent.changeText(screen.getByLabelText('Pairing link'), 'https://host.example/pair#code=abc');
  await fireEvent.press(screen.getByRole('button', { name: 'Continue' }));
  await fireEvent.press(screen.getByRole('button', { name: 'Pair' }));
  expect(screen.getByRole('alert')).toHaveTextContent('The code was used or expired');
  await view.rerender(<PairFixture focused={false} />);
  await view.rerender(<PairFixture />);
  expect(screen.queryByRole('alert')).not.toBeOnTheScreen();
  expect(above.state.message).toBeUndefined();
});

// Defect: an exchange error kept above the route greets the next visit to the page.
test('leaving the page forgets an exchange error but keeps a failed save with its credential', async () => {
  globalThis.fetch = jest.fn(async () => ({ status: 401, json: async () => ({ reason: 'invalid_pairing_code' }) })) as unknown as typeof fetch;
  function Kept({ shown }: { shown: boolean }) {
    const [value, setValue] = useState<PairingState>({ pending: false });
    useEffect(() => { above.state = value; });
    return <MotionProvider><SheetsProvider>{shown && <PairScreen client={idle} focused recovery={{ state: value, setState: setValue }} onDone={() => {}} />}</SheetsProvider></MotionProvider>;
  }
  const view = await render(<Kept shown />);
  await pasteAndContinue('https://host.example/pair#code=abc');
  await fireEvent.press(screen.getByRole('button', { name: 'Pair' }));
  expect(above.state.message).toBe('The code was used or expired');
  await view.rerender(<Kept shown={false} />);
  expect(above.state.message).toBeUndefined();

  fakePair();
  await view.rerender(<Kept shown />);
  await pasteAndContinue('https://host.example/pair#code=abc');
  secure.set('minicode.deviceKey.v1', '0123456789abcdef0123456789abcdef');
  jest.mocked(SecureStore.setItemAsync).mockRejectedValueOnce(new Error('Keychain locked'));
  await fireEvent.press(screen.getByRole('button', { name: 'Pair' }));
  await view.rerender(<Kept shown={false} />);
  expect(above.state.credential).toBeDefined();
  expect(above.state.message).toMatch(/Keychain locked\. Retry saving/);
});

// Owner 2026-10-30. Defects: the scanner covers the page on arrival, so Pairing link and Paste sit
// behind it, or it waits behind an Allow camera button after Scan QR code is pressed.
test('the scanner opens only from Scan QR code, and asks for the camera itself', async () => {
  mockCamera.initial = { granted: false, canAskAgain: true };
  await render(<PairFixture />);
  await openedSheet();
  expect(screen.queryByLabelText('Host QR scanner')).not.toBeOnTheScreen();
  expect(mockCamera.requests).toBe(0);
  expect(screen.getByLabelText('Pairing link')).toBeOnTheScreen();
  await openScanner();
  expect(mockCamera.requests).toBe(1);
  expect(screen.getByLabelText('Host QR scanner')).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Allow camera' })).not.toBeOnTheScreen();
});

// Defects: a refused camera leaves the scanner with nothing to do about it, or asks again in a loop.
test('a refused camera offers Settings and never asks again', async () => {
  mockCamera.initial = { granted: false, canAskAgain: true };
  mockCamera.answer = { granted: false, canAskAgain: false };
  const settings = jest.spyOn(Linking, 'openSettings').mockResolvedValue();
  await render(<PairFixture />);
  await openScanner();
  expect(mockCamera.requests).toBe(1);
  expect(screen.queryByLabelText('Host QR scanner')).not.toBeOnTheScreen();
  expect(screen.getByText('Allow the camera in Settings to scan the code.')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Open Settings' }));
  expect(settings).toHaveBeenCalledTimes(1);
  expect(mockCamera.requests).toBe(1);
});

// Owner 2026-10-12. Defects: the exchange's progress shows as a line under the buttons instead of
// in the Pair button that started it, Pair can be tapped again meanwhile, or a failure reads like
// ordinary text instead of in the error red.
test('Pair shows the exchange running in itself, and its failure in red', async () => {
  let fail!: (error: Error) => void;
  globalThis.fetch = jest.fn(() => new Promise((_, reject) => { fail = reject; })) as unknown as typeof fetch;
  await render(<PairFixture />);
  await pasteAndContinue('https://host.example/pair#code=abc');
  await fireEvent.press(screen.getByRole('button', { name: 'Pair' }));
  expect(screen.getByRole('button', { name: 'Pair' })).toBeBusy();
  expect(screen.getByRole('button', { name: 'Pair' })).toBeDisabled();
  expect(screen.getByRole('button', { name: 'Cancel' })).toBeDisabled();
  expect(screen.getByText('https://host.example')).toBeOnTheScreen();
  expect(screen.queryByText('Pairing…')).not.toBeOnTheScreen();
  await act(async () => { fail(new Error('Network request failed')); });
  expect(screen.getByRole('alert')).toHaveTextContent('Could not reach the host');
  expect(screen.getByRole('alert')).toHaveStyle({ color: deriveTheme(DEFAULT_APPEARANCE).failed });
  expect(screen.queryByRole('button', { name: 'Pair' })).not.toBeOnTheScreen();
});

// Owner 2026-10-14 ("Replace, ask on drafts"). The machine at a saved address answers with a new
// environment id: it was reset, and the drafts this iPhone kept for the old one have nowhere to go.
describe('a reset machine with drafts on this iPhone', () => {
  const old: SavedMachine = { environmentId: 'old', baseUrl: 'https://host.example', name: 'mac-pro', state: 'disconnected', history: [] };
  function work() {
    const forgotten: string[] = [];
    return { forgotten, store: { machineWork: (machine: string) => ({ drafts: machine === 'old' && !forgotten.includes(machine) ? 2 : 0, pending: 0, uncertain: 0, queued: 0 }), forgetMachine: (machine: string) => { forgotten.push(machine); } } };
  }
  async function pairReset(store: ReturnType<typeof work>['store']) {
    fakePair();
    updatePrefs({ machines: [old] });
    await render(<PairFixture machine={old} client={store} />);
    await pasteAndContinue('https://host.example/pair#code=abc');
    await fireEvent.press(screen.getByRole('button', { name: 'Pair' }));
    await openedSheet();
  }

  // Defect: the drafts are deleted without a word, or the spent code is dropped instead of saved.
  test('asks once, and Connect deletes them and replaces the entry', async () => {
    const { forgotten, store } = work();
    await pairReset(store);
    expect(screen.getByText('mac-pro was reset')).toBeOnTheScreen();
    expect(screen.getByText('2 drafts will be deleted.')).toBeOnTheScreen();
    await fireEvent.press(screen.getByRole('button', { name: 'Connect' }));
    expect(await screen.findByText('Paired with mac-pro')).toBeOnTheScreen();
    expect(machines()).toEqual([['remote', 'paired']]);
    expect(forgotten).toEqual(['old']);
    expect(JSON.parse(secure.get('minicode.machineToken.v1.remote')!)).toEqual({ deviceId: 'phone-1', deviceToken: 'token' });
  });

  // Defect: Cancel deletes the drafts or saves the pairing anyway, or drops the spent code silently.
  test('Cancel keeps the drafts and the old entry, saves nothing, and says how to revoke this iPhone there', async () => {
    const { forgotten, store } = work();
    await pairReset(store);
    await fireEvent.press(screen.getAllByRole('button', { name: 'Cancel' }).at(-1)!);
    expect(await screen.findByRole('alert')).toHaveTextContent(/^Not saved\. Revoke this iPhone on mac-pro: minicode-host devices revoke phone-1$/);
    expect(machines()).toEqual([['old', 'disconnected']]);
    expect(forgotten).toEqual([]);
    expect(secure.has('minicode.machineToken.v1.remote')).toBe(false);
  });
});
