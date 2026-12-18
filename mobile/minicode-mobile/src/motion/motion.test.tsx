import { useEffect } from 'react';
import { AccessibilityInfo, AppState, Text, type AppStateStatus } from 'react-native';
import { NavigationContext } from '@react-navigation/native';
import { act, render, screen } from '@testing-library/react-native';
import type { SharedValue } from 'react-native-reanimated';
import { Elapsed } from './Elapsed';
import { MotionProvider, useMotion } from './MotionProvider';
import { clockState } from './clock';

let appStateListeners: ((state: AppStateStatus) => void)[] = [];
let intervals = new Set<unknown>();
let reduceMotion = false;
beforeEach(() => {
  jest.useFakeTimers({ now: 1_000_000 });
  // React Native's jest setup mocks `currentState` as a function; the app reads a status string.
  Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true, writable: true });
  appStateListeners = [];
  reduceMotion = false;
  intervals = new Set();
  const { setInterval: start, clearInterval: stop } = globalThis;
  jest.spyOn(globalThis, 'setInterval').mockImplementation(((callback: () => void, ms?: number) => { const id = start(callback, ms); intervals.add(id); return id; }) as typeof setInterval);
  jest.spyOn(globalThis, 'clearInterval').mockImplementation(id => { intervals.delete(id); stop(id); });
  jest.spyOn(AppState, 'addEventListener').mockImplementation((_type, listener) => {
    appStateListeners.push(listener as (state: AppStateStatus) => void);
    return { remove: () => { appStateListeners = appStateListeners.filter(item => item !== listener); } };
  });
  jest.spyOn(AccessibilityInfo, 'isReduceMotionEnabled').mockImplementation(async () => reduceMotion);
});
const mockedCurrentState = Object.getOwnPropertyDescriptor(AppState, 'currentState')!;
afterEach(() => { jest.useRealTimers(); jest.restoreAllMocks(); Object.defineProperty(AppState, 'currentState', mockedCurrentState); });
async function setAppState(state: AppStateStatus) { await act(async () => { for (const listener of appStateListeners) listener(state); }); }

const probe: { time?: SharedValue<number>; active?: boolean } = {};
/** Reports what a consumer of the clock sees. */
function ClockProbe() {
  const motion = useMotion();
  useEffect(() => { probe.time = motion.time; probe.active = motion.active; });
  return null;
}

function Rows({ count }: { count: number }) {
  return <MotionProvider><ClockProbe />{Array.from({ length: count }, (_, index) => <Text key={index}><Elapsed since={1_000_000} /></Text>)}</MotionProvider>;
}

// Perf test 9. Defects: an interval per elapsed label, or a clock that keeps running in the background.
test('one clock serves every row and stops in the background', async () => {
  const one = await render(<Rows count={1} />);
  await act(async () => {});
  expect(intervals.size).toBe(1);
  await one.unmount();
  expect(intervals.size).toBe(0);
  await render(<Rows count={5} />);
  await act(async () => {});
  expect(intervals.size).toBe(1);
  expect(clockState().appActive).toBe(true);
  await setAppState('background');
  expect(intervals.size).toBe(0);
  expect(clockState().appActive).toBe(false);
  expect(probe.active).toBe(false);
  await setAppState('active');
  expect(intervals.size).toBe(1);
});

// Perf test 10. Defect: the ticking time lives in a parent's state, so the whole row re-renders each second.
test('a second re-renders only the Elapsed leaf', async () => {
  const rendered = jest.fn();
  function Row({ onRender }: { onRender: () => void }) { onRender(); return <Text>Opus working for <Elapsed since={1_000_000 - 59_000} /></Text>; }
  await render(<MotionProvider><Row onRender={rendered} /></MotionProvider>);
  expect(screen.getByText('0:59')).toBeOnTheScreen();
  const before = rendered.mock.calls.length;
  await act(async () => { jest.advanceTimersByTime(1000); });
  expect(screen.getByText('1:00')).toBeOnTheScreen();
  await act(async () => { jest.advanceTimersByTime(61 * 60 * 1000); });
  expect(screen.getByText('1:02:00')).toBeOnTheScreen();
  expect(rendered).toHaveBeenCalledTimes(before);
});

const navigation = (focused: boolean) => ({ isFocused: () => focused, addListener: () => () => {} }) as never;
/** Whether a consumer of the clock animates, mounted on a screen that is or is not focused. */
async function activeOn(focused?: boolean) {
  const tree = <ClockProbe />;
  await render(<MotionProvider>{focused === undefined ? tree : <NavigationContext.Provider value={navigation(focused)}>{tree}</NavigationContext.Provider>}</MotionProvider>);
  await act(async () => {});
  return probe.active;
}

// Perf test 22. Defect: animation keeps running for Reduce Motion users or on hidden screens.
test('Reduce Motion or an unfocused screen holds the clock', async () => {
  expect(await activeOn()).toBe(true);
  await screen.unmount();
  reduceMotion = true;
  expect(await activeOn()).toBe(false);
  await screen.unmount();
  reduceMotion = false;
  expect(await activeOn(false)).toBe(false);
  await screen.unmount();
  expect(await activeOn(true)).toBe(true);
});

// Defects: the clock ticking while nothing animates, which runs every animated style on every
// frame, or an idle consumer still reading the live clock.
test('the clock runs only while a consumer animates, and an idle consumer reads a value that never ticks', async () => {
  const reanimated = jest.requireMock<{ useFrameCallback: (...args: unknown[]) => { isActive: boolean } }>('react-native-reanimated');
  const original = reanimated.useFrameCallback;
  let frame: { isActive: boolean } | undefined;
  const spy = jest.spyOn(reanimated, 'useFrameCallback').mockImplementation((...args: unknown[]) => (frame = original(...args)));
  const seen: { time?: SharedValue<number>; active?: boolean } = {};
  function Consumer({ animate }: { animate: boolean }) {
    const motion = useMotion(animate);
    useEffect(() => { seen.time = motion.time; seen.active = motion.active; });
    return null;
  }
  try {
    const view = await render(<MotionProvider><ClockProbe /><Consumer animate={false} /></MotionProvider>);
    await act(async () => {});
    expect(frame?.isActive).toBe(true);
    await view.rerender(<MotionProvider><Consumer animate={false} /></MotionProvider>);
    await act(async () => {});
    expect(frame?.isActive).toBe(false);
    expect(seen.active).toBe(false);
    const still = seen.time;
    await view.rerender(<MotionProvider><Consumer animate /></MotionProvider>);
    await act(async () => {});
    expect(frame?.isActive).toBe(true);
    expect(seen.time).not.toBe(still);
    await view.rerender(<MotionProvider><Consumer animate={false} /></MotionProvider>);
    await act(async () => {});
    expect(frame?.isActive).toBe(false);
    expect(seen.time).toBe(still);
  } finally { spy.mockRestore(); }
});
