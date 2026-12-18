import { Profiler } from 'react';
import { AppState, Text, type AppStateStatus } from 'react-native';
import { NavigationContext } from '@react-navigation/native';
import { act, fireEvent, render, screen } from '@testing-library/react-native';
import { DEFAULT_APPEARANCE, deriveTheme } from '@minicode/theme';
import { getByGestureTestId } from 'react-native-gesture-handler/jest-utils';
import * as ImagePicker from 'expo-image-picker';
import { AppearancePage } from './AppearancePage';
import { ThemeProvider, useTheme } from '../../theme/ThemeProvider';
import { DEFAULT_PREFS, loadPrefsSync, prefsSnapshot, updatePrefs, usePrefs } from '../../data/prefs';
import { fakeFileSystem } from '../../testing/fakeFileSystem';
import { ToastHost } from '../../ui/Toast';
import { SheetsProvider } from '../../sheets/SheetsHost';
import { settleSheets } from '@minicode/modals/testing';

// The preview's turn line asks whether motion may play; the app's clock and its AppState listener stay out of this page's tests.
jest.mock('../../motion/MotionProvider', () => ({ useMotionPlays: () => false, useMotion: () => ({ time: { value: 0, get: () => 0 }, active: false }) }));

jest.mock('../../data/machines', () => ({ useInitialMachine: () => undefined, useConnectingText: () => undefined }));
jest.mock('@minicode/theme', () => {
  const theme = jest.requireActual('@minicode/theme');
  return { ...theme, deriveTheme: jest.fn(theme.deriveTheme) };
});

const themeRenders = jest.fn();
const prefsRenders = jest.fn();
const pageRenders = jest.fn();
const events = new Map<string, () => void>();
const navigation = {
  isFocused: () => true,
  addListener: (name: string, callback: () => void) => { events.set(name, callback); return () => { events.delete(name); }; },
};
let frames: Map<number, FrameRequestCallback>;
let frameId: number;
function ThemeProbe() { const theme = useTheme(); themeRenders(); return <Text testID="outside-theme">{theme.bg}</Text>; }
function PrefsProbe() { return <Text testID="outside-strength">{usePrefs().prefs.chatBackground.strength}</Text>; }
async function frame() {
  await act(() => { const pending = frames; frames = new Map(); for (const callback of pending.values()) callback(0); });
}
async function adjust(name: string, actionName = 'increment') {
  await fireEvent(screen.getByRole('adjustable', { name }), 'accessibilityAction', { nativeEvent: { actionName } });
  await frame();
}
async function mount(appearance = DEFAULT_APPEARANCE) {
  loadPrefsSync();
  updatePrefs({ appearance, chatBackground: { kind: 'mascots', strength: 22 } });
  const view = await render(<NavigationContext.Provider value={navigation as never}>
    <ThemeProvider>
      <ThemeProbe />
      <Profiler id="prefs" onRender={prefsRenders}><PrefsProbe /></Profiler>
      <SheetsProvider><Profiler id="page" onRender={pageRenders}><AppearancePage /></Profiler></SheetsProvider>
      <ToastHost />
    </ThemeProvider>
  </NavigationContext.Provider>);
  themeRenders.mockClear(); prefsRenders.mockClear(); pageRenders.mockClear();
  jest.mocked(deriveTheme).mockClear();
  return view;
}
beforeEach(() => {
  events.clear(); frames = new Map(); frameId = 0;
  jest.spyOn(global, 'requestAnimationFrame').mockImplementation(callback => { frames.set(++frameId, callback); return frameId; });
  jest.spyOn(global, 'cancelAnimationFrame').mockImplementation(id => { if (id != null) frames.delete(id); });
});
afterEach(() => jest.restoreAllMocks());

test('uses the shared Color labels and offers no Clock choice or preview, since times follow the phone', async () => {
  await mount();
  expect(screen.getByRole('adjustable', { name: 'Background lightness' })).toBeOnTheScreen();
  expect(screen.getByText('Accent color')).toBeOnTheScreen();
  expect(screen.queryByText('Clock')).not.toBeOnTheScreen();
  expect(screen.queryByTestId('appearance-preview')).not.toBeOnTheScreen();
  expect(screen.getByRole('radio', { name: 'Photo' })).toBeOnTheScreen();
  expect(screen.getAllByRole('header').map(node => node.props.children)).toEqual(['Color', 'Chat background', 'Orb style', 'Appearance']);
});

// Defect: a slider publishes every intermediate value to the app and performs file I/O per step.
test.each(['Hue', 'Saturation', 'Background lightness', 'Strength'])('%s isolates five steps to the page', async name => {
  await mount();
  await fireEvent(screen.getByRole('adjustable', { name }), 'layout', { nativeEvent: { layout: { width: 222 } } });
  const writesBefore = fakeFileSystem.operations().filter(op => op.op === 'write').length;
  pageRenders.mockClear();
  for (let step = 0; step < 5; step++) {
    await act(() => getByGestureTestId(`slider ${name}`).handlers.onUpdate?.({ x: 31 + step * 30 } as never));
    await frame();
  }
  const counts = { page: pageRenders.mock.calls.length, theme: themeRenders.mock.calls.length, prefs: prefsRenders.mock.calls.length, derivations: jest.mocked(deriveTheme).mock.calls.length, writes: fakeFileSystem.operations().filter(op => op.op === 'write').length - writesBefore };
  console.log('APPEARANCE_STEPS', name, JSON.stringify(counts));
  expect(counts.theme).toBe(0);
  expect(counts.prefs).toBe(0);
  expect(counts.page).toBe(5);
  expect(counts.writes).toBe(0);
  expect(counts.derivations).toBe(name === 'Strength' ? 0 : 5);
});

// Defect: leaving loses the draft or publishes it twice (blur then unmount).
test('leaving publishes the draft once and hue uses five-degree steps', async () => {
  const view = await mount();
  await adjust('Hue');
  expect(screen.getByText('245')).toBeOnTheScreen();
  expect(prefsSnapshot().prefs.appearance).toEqual(DEFAULT_APPEARANCE);
  await act(() => events.get('blur')?.());
  expect(prefsSnapshot().prefs.appearance.hue).toBe(245);
  expect(themeRenders).toHaveBeenCalledTimes(1);
  expect(prefsRenders).toHaveBeenCalledTimes(1);
  await view.unmount();
  expect(themeRenders).toHaveBeenCalledTimes(1);
});

// Defect: backgrounding publishes a draft, or a restart loses the checkpoint.
test('backgrounding saves without applying and a restart restores the draft', async () => {
  let background: ((state: AppStateStatus) => void) | undefined;
  jest.spyOn(AppState, 'addEventListener').mockImplementation((name, callback) => {
    if (name === 'change') background = callback;
    return { remove: jest.fn() };
  });
  await mount();
  await fireEvent(screen.getByRole('adjustable', { name: 'Saturation' }), 'layout', { nativeEvent: { layout: { width: 222 } } });
  // No animation frame or drag-end callback: backgrounding must save the latest pending step.
  await act(() => getByGestureTestId('slider Saturation').handlers.onUpdate?.({ x: 21 } as never));
  await act(() => background?.('background'));
  expect(prefsSnapshot().prefs.appearance.saturation).toBe(0);
  expect(themeRenders).not.toHaveBeenCalled();
  await act(() => { expect(loadPrefsSync().appearance.saturation).toBe(5); });
});

// Defect: each native event renders, equal snapped values derive again, or cancellation loses the last value.
test('coalesces a burst to one frame and checkpoints the last snapped value on cancellation', async () => {
  await mount();
  await fireEvent(screen.getByRole('adjustable', { name: 'Hue' }), 'layout', { nativeEvent: { layout: { width: 222 } } });
  const writes = fakeFileSystem.operations().filter(op => op.op === 'write').length;
  for (const x of [31, 61, 91]) await act(() => getByGestureTestId('slider Hue').handlers.onUpdate?.({ x } as never));
  expect(pageRenders).not.toHaveBeenCalled();
  expect(fakeFileSystem.operations().filter(op => op.op === 'write')).toHaveLength(writes);
  await frame();
  expect(pageRenders).toHaveBeenCalledTimes(1);
  expect(deriveTheme).toHaveBeenCalledTimes(1);
  expect(screen.getByText('145')).toBeOnTheScreen();
  await act(() => getByGestureTestId('slider Hue').handlers.onUpdate?.({ x: 92 } as never));
  await frame();
  expect(pageRenders).toHaveBeenCalledTimes(1);
  await act(() => getByGestureTestId('slider Hue').handlers.onFinalize?.({} as never, false));
  expect(fakeFileSystem.operations().filter(op => op.op === 'write')).toHaveLength(writes + 1);
  expect(themeRenders).not.toHaveBeenCalled();
  expect(prefsRenders).not.toHaveBeenCalled();
  expect(prefsSnapshot().prefs.appearance).toEqual(DEFAULT_APPEARANCE);
  await act(() => { expect(loadPrefsSync().appearance.hue).toBe(145); });
});

// Defect: native-stack removal without blur drops a draft waiting for its next animation frame.
test('unmount without blur applies the latest pending value and cancels its frame', async () => {
  const view = await mount();
  await fireEvent(screen.getByRole('adjustable', { name: 'Hue' }), 'layout', { nativeEvent: { layout: { width: 222 } } });
  await act(() => getByGestureTestId('slider Hue').handlers.onUpdate?.({ x: 209 } as never));
  expect(pageRenders).not.toHaveBeenCalled();
  await view.unmount();
  expect(prefsSnapshot().prefs.appearance.hue).toBe(355);
  expect(frames.size).toBe(0);
  expect(loadPrefsSync().appearance.hue).toBe(355);
});

// Defect: a failed checkpoint silently applies unsaved colors, or marks them saved and cannot retry.
test('a failed checkpoint shows an error, keeps the draft, and retries on leaving', async () => {
  await mount();
  await fireEvent(screen.getByRole('adjustable', { name: 'Hue' }), 'layout', { nativeEvent: { layout: { width: 222 } } });
  await act(() => getByGestureTestId('slider Hue').handlers.onUpdate?.({ x: 61 } as never));
  fakeFileSystem.fail('write', { torn: true, error: new Error('disk full') });
  await act(() => getByGestureTestId('slider Hue').handlers.onFinalize?.({} as never, true));
  expect(screen.getByRole('alert')).toHaveTextContent("Couldn't save settings: disk full");
  expect(prefsSnapshot().prefs.appearance).toEqual(DEFAULT_APPEARANCE);
  await frame();
  expect(screen.getByText('90')).toBeOnTheScreen();
  await act(() => events.get('blur')?.());
  expect(prefsSnapshot().prefs.appearance.hue).toBe(90);
  await act(() => { expect(loadPrefsSync().appearance.hue).toBe(90); });
});

// Defects: reset skips confirmation, cancellation changes preferences, or confirmation leaves page settings behind.
test('Reset confirms every appearance default while colors preview locally until leaving', async () => {
  const original = { hue: 120, saturation: 35, lightness: 14, accent: '#ec4899' };
  await mount(original);
  await fireEvent.press(screen.getByRole('radio', { name: 'Accent #10b981' }));
  await frame();
  expect(screen.getByRole('radio', { name: 'Accent #10b981' })).toBeChecked();
  expect(prefsSnapshot().prefs.appearance).toEqual(original);
  await fireEvent.press(screen.getByRole('radio', { name: 'Lattice' }));
  expect(screen.getByRole('radio', { name: 'Lattice' })).toBeChecked();
  const confirm = async () => {
    await fireEvent.press(screen.getByRole('button', { name: 'Default' }));
    await frame();
    await frame();
    await act(async () => { settleSheets(); });
    expect(screen.getByRole('header', { name: 'Reset appearance?' })).toBeOnTheScreen();
  };
  await confirm();
  await fireEvent.press(screen.getByRole('button', { name: 'Cancel' }));
  await act(async () => { settleSheets(); });
  expect(screen.getByRole('radio', { name: 'Accent #10b981' })).toBeChecked();
  expect(prefsSnapshot().prefs).toMatchObject({ appearance: original, orbStyle: 'lattice' });
  await confirm();
  await fireEvent.press(screen.getByRole('button', { name: 'Yes' }));
  await act(async () => { settleSheets(); });
  expect(screen.getByRole('radio', { name: 'Accent default' })).toBeChecked();
  expect(prefsSnapshot().prefs.orbStyle).toBe('rings');
  expect(screen.getByRole('radio', { name: 'Rings' })).toBeChecked();
  expect(screen.getByTestId('appearance-page')).toHaveStyle({ backgroundColor: 'rgb(23, 23, 23)' });
  expect(prefsSnapshot().prefs.appearance).toEqual(original);
  expect(themeRenders).not.toHaveBeenCalled();
  await act(() => events.get('blur')?.());
  expect(prefsSnapshot().prefs).toMatchObject({ appearance: DEFAULT_APPEARANCE, chatBackground: DEFAULT_PREFS.chatBackground });
  expect(themeRenders).toHaveBeenCalledTimes(1);
});

// Defect: choosing a background after saving Strength overwrites that checkpoint with the applied strength.
test('background choices preserve the draft strength without exposing it early', async () => {
  await mount();
  await adjust('Strength');
  expect(screen.getByText('25%')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('radio', { name: 'None' }));
  expect(prefsSnapshot().prefs.chatBackground).toEqual({ kind: 'none', strength: 22 });
  await fireEvent.press(screen.getByRole('radio', { name: 'Mascots' }));
  expect(screen.getByText('25%')).toBeOnTheScreen();
  // Read the persisted record without simulating a restart (which deliberately publishes it).
  const records = fakeFileSystem.files().filter(path => /prefs-[ab]\.json$/.test(path)).map(path => JSON.parse(fakeFileSystem.readText(path)!));
  expect(records.sort((a, b) => b.seq - a.seq)[0].chatBackground).toEqual({ kind: 'mascots', strength: 25 });
  await act(() => events.get('blur')?.());
  expect(prefsSnapshot().prefs.chatBackground).toEqual({ kind: 'mascots', strength: 25 });
});

// Defect: the photo handler saves its applied strength over the draft, or a late picker checkpoints stale colors.
test('photo selection preserves draft strength and late completion cannot overwrite another edit', async () => {
  const view = await mount();
  await adjust('Strength');
  const uri = `${fakeFileSystem.roots.cache}picked.jpg`;
  fakeFileSystem.writeText(uri, 'pixels');
  jest.mocked(ImagePicker.launchImageLibraryAsync).mockResolvedValueOnce({ canceled: false, assets: [{ uri, width: 1, height: 1 }] } as ImagePicker.ImagePickerResult);
  await fireEvent.press(screen.getByRole('radio', { name: 'Photo' }));
  expect(screen.getByRole('radio', { name: 'Photo' })).toBeChecked();
  expect(prefsSnapshot().prefs.chatBackground).toMatchObject({ kind: 'photo', strength: 22 });
  expect(screen.getByText('25%')).toBeOnTheScreen();
  await act(() => events.get('blur')?.());
  expect(prefsSnapshot().prefs.chatBackground).toMatchObject({ kind: 'photo', strength: 25 });
  await act(() => events.get('focus')?.());
  let finish!: (result: ImagePicker.ImagePickerResult) => void;
  jest.mocked(ImagePicker.launchImageLibraryAsync).mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
  await fireEvent.press(screen.getByRole('radio', { name: 'Photo' }));
  await view.unmount();
  const appearance = { ...DEFAULT_APPEARANCE, hue: 35 };
  updatePrefs({ appearance, chatBackground: { kind: 'none', strength: 40 } });
  await act(async () => { finish({ canceled: true, assets: null }); });
  expect(loadPrefsSync()).toMatchObject({ appearance, chatBackground: { kind: 'none', strength: 40 } });
});
