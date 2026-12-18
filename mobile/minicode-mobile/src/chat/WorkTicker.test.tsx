import { AccessibilityInfo, AppState, StyleSheet } from 'react-native';
import { act, render, screen, within } from '@testing-library/react-native';
import { WORK_HOLD_MS, type WorkStatus } from '@minicode/core';
import { MotionProvider } from '../motion/MotionProvider';
import { WorkTicker } from './WorkTicker';

let reduceMotion = false;
const mockedCurrentState = Object.getOwnPropertyDescriptor(AppState, 'currentState')!;
beforeEach(() => {
  jest.useFakeTimers({ now: 1_000_000 });
  Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true, writable: true });
  reduceMotion = false;
  jest.spyOn(AccessibilityInfo, 'isReduceMotionEnabled').mockImplementation(async () => reduceMotion);
});
afterEach(() => { jest.useRealTimers(); jest.restoreAllMocks(); Object.defineProperty(AppState, 'currentState', mockedCurrentState); });

const live = (label: string, wave = true): WorkStatus => ({ key: label, label, live: true, wave });
const summary: WorkStatus = { key: 'summary', label: 'Read 2 files · Edited refresh.ts', live: false, wave: false };
async function mount(status: WorkStatus) {
  const view = await render(<MotionProvider><WorkTicker status={status} style={{ fontSize: 14 }} /></MotionProvider>);
  await act(async () => {});
  return (next: WorkStatus) => view.rerender(<MotionProvider><WorkTicker status={next} style={{ fontSize: 14 }} /></MotionProvider>);
}
const waves = () => screen.queryAllByTestId('wave', { includeHiddenElements: true }).length;

// Owner, 2026-10-13. Defects: a fast call flickering past because the hold was skipped, or the wave
// running on a status the user must act on or on a settled summary.
test('a live status holds before the next replaces it, and only a working status waves', async () => {
  const push = await mount(live('Thinking…'));
  expect(waves()).toBe(1);
  await push(live('Reading file…'));
  await act(async () => { jest.advanceTimersByTime(WORK_HOLD_MS - 50); });
  expect(screen.queryByText('Reading file…')).not.toBeOnTheScreen();
  await act(async () => { jest.advanceTimersByTime(50); });
  expect(screen.getByText('Reading file…')).toBeOnTheScreen();
  await push(live('Waiting for approval…', false));
  await act(async () => { jest.advanceTimersByTime(WORK_HOLD_MS * 2); });
  expect(screen.getByText('Waiting for approval…')).toBeOnTheScreen();
  expect(waves()).toBe(0);
  await push(summary);
  await act(async () => { jest.advanceTimersByTime(WORK_HOLD_MS * 2); });
  expect(screen.getByText('Read 2 files · Edited refresh.ts')).toBeOnTheScreen();
  expect(waves()).toBe(0);
});

// D108. Defects: a view per character comes back (a long label costs dozens of animated views),
// or the band animates opacity, which must never move on or over blur (D51).
test('a waving line moves one band, by transform, however long its label', async () => {
  const label = 'Exploring project… across a label much longer than any status word';
  await mount(live(label));
  const wave = screen.getByTestId('wave', { includeHiddenElements: true });
  const bands = within(wave).queryAllByTestId('wave-band', { includeHiddenElements: true });
  expect(bands).toHaveLength(1);
  expect(within(wave).getAllByText(label, { includeHiddenElements: true })).toHaveLength(1);
  const style = StyleSheet.flatten(bands[0]!.props.style) as Record<string, unknown>;
  // Unmeasured, the band waits just off the label's left edge.
  expect(style.transform).toEqual([{ translateX: -4 * Array.from(label).length }]);
  expect(style).not.toHaveProperty('opacity');
  expect(screen.getByText(label)).toBeOnTheScreen();
});

// Defect: Reduce Motion still waving, or still holding a status back.
test('with Reduce Motion a status swaps in at once, without the wave', async () => {
  reduceMotion = true;
  const push = await mount(live('Thinking…'));
  expect(screen.getByText('Thinking…')).toBeOnTheScreen();
  expect(waves()).toBe(0);
  await push(live('Editing file…'));
  expect(screen.getByText('Editing file…')).toBeOnTheScreen();
  expect(screen.queryByText('Thinking…')).not.toBeOnTheScreen();
});
