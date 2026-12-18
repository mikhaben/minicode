import { useEffect } from 'react';
import { AccessibilityInfo, AppState, StyleSheet, type ViewStyle } from 'react-native';
import { NavigationContext } from '@react-navigation/native';
import { act, render, screen } from '@testing-library/react-native';
import { DEFAULT_APPEARANCE, deriveTheme } from '@minicode/theme';
import type { SharedValue } from 'react-native-reanimated';
import { MotionProvider, useMotion } from '../motion/MotionProvider';
import { radius, size } from '../theme/type';
import { StatusDot } from './StatusDot';

const descriptor = Object.getOwnPropertyDescriptor(AppState, 'currentState')!;
beforeEach(() => {
  Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true });
  jest.spyOn(AccessibilityInfo, 'isReduceMotionEnabled').mockResolvedValue(false);
});
afterEach(() => { jest.restoreAllMocks(); Object.defineProperty(AppState, 'currentState', descriptor); });

// Wrong status mappings must not turn ordinary idle or a completed report into attention.
test('every row state is a dot in its status ink with its label, and idle draws nothing', async () => {
  await render(<MotionProvider><StatusDot status="working" label="Working..." /><StatusDot status="sending" /><StatusDot status="background" /><StatusDot status="needs" /><StatusDot status="failed" /><StatusDot status="unseen" /><StatusDot status="idle" /></MotionProvider>);
  const theme = deriveTheme(DEFAULT_APPEARANCE);
  expect(screen.getByText('Working...')).toHaveStyle({ color: theme.working });
  const inks = { working: theme.working, sending: theme.working, background: theme.working, needs: theme.needs, failed: theme.failed, unseen: theme.done } as const;
  for (const [status, ink] of Object.entries(inks)) expect(screen.getByTestId(`${status}-dot`)).toHaveStyle({ backgroundColor: ink });
  expect(screen.queryByLabelText('Idle')).toBeNull();
});

// A frame clock is driven directly here; Jest does not render native Reanimated frames.
test('finished, needs-you and failed dots pulse on the shared clock while working dots hold still', async () => {
  let time!: SharedValue<number>;
  function LiveClock() {
    const motion = useMotion();
    useEffect(() => { time = motion.time; });
    return null;
  }
  const tree = (label: string) => <MotionProvider><LiveClock /><StatusDot status="unseen" label={label} /><StatusDot status="needs" label={label} /><StatusDot status="failed" label={label} /><StatusDot status="working" label={label} /></MotionProvider>;
  const view = await render(tree('a'));
  await act(async () => {});
  for (const status of ['unseen', 'needs', 'failed']) expect(screen.getByTestId(`${status}-dot`)).toHaveStyle({ opacity: 1 });
  time.value = 1000;
  await view.rerender(tree('b'));
  for (const status of ['unseen', 'needs', 'failed']) expect(screen.getByTestId(`${status}-dot`)).toHaveStyle({ opacity: 0.5 });
  expect(StyleSheet.flatten(screen.getByTestId('working-dot').props.style).opacity).toBeUndefined();
});

test.each(['reduced', 'background', 'unfocused'] as const)('%s motion holds static status equivalents', async mode => {
  if (mode === 'reduced') jest.mocked(AccessibilityInfo.isReduceMotionEnabled).mockResolvedValue(true);
  if (mode === 'background') Object.defineProperty(AppState, 'currentState', { value: 'background', configurable: true });
  const navigation = { isFocused: () => mode !== 'unfocused', addListener: () => () => {} } as never;
  await render(<MotionProvider><NavigationContext.Provider value={navigation}><StatusDot status="working" label="Working..." /><StatusDot status="unseen" /><StatusDot status="needs" /></NavigationContext.Provider></MotionProvider>);
  await act(async () => {});
  expect(screen.getByText('Working...')).toBeOnTheScreen();
  for (const status of ['unseen', 'needs']) expect(screen.getByTestId(`${status}-dot`)).toHaveStyle({ opacity: 1 });
});

test('scheduled status draws two thin rounded amber bars sized to the status dot without pulsing', async () => {
  await render(<MotionProvider><StatusDot status="scheduled" /></MotionProvider>);
  const theme = deriveTheme(DEFAULT_APPEARANCE);
  const label = screen.getByLabelText('Scheduled to resume at reset');
  expect(label).toBeOnTheScreen();
  const mark = screen.getByTestId('scheduled-pause');
  expect(mark.queryAll(node => node.type === 'RNSVGSvgView')).toHaveLength(0);
  const bars = mark.children;
  expect(bars).toHaveLength(2);
  for (const bar of bars) {
    if (typeof bar === 'string') throw new Error('Expected a pause bar view');
    const style = StyleSheet.flatten<ViewStyle>(bar.props.style);
    expect(style).toMatchObject({ backgroundColor: theme.needs, borderRadius: radius.pill });
    expect(style.width).toBe(2);
    expect(style.height).toBeGreaterThanOrEqual(size.dot);
    expect(style.height).toBeLessThanOrEqual(10);
    expect(style.opacity).toBeUndefined();
  }
  const container = StyleSheet.flatten(mark.props.style);
  expect(container).toMatchObject({ flexDirection: 'row', alignItems: 'center', gap: 2 });
});
