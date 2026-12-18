import { AccessibilityInfo, AppState, StyleSheet } from 'react-native';
import { act, render, screen, within } from '@testing-library/react-native';
import type { TestInstance } from 'test-renderer';
import { MotionProvider } from '../motion/MotionProvider';
import { LOADING_LOOKS, LoadingState } from './LoadingState';

const mockedCurrentState = Object.getOwnPropertyDescriptor(AppState, 'currentState')!;
beforeEach(() => {
  Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true, writable: true });
  jest.spyOn(AccessibilityInfo, 'isReduceMotionEnabled').mockImplementation(async () => true);
});
afterEach(() => { jest.restoreAllMocks(); Object.defineProperty(AppState, 'currentState', mockedCurrentState); });

const svgs = (node: TestInstance) => node.queryAll(child => child.type === 'RNSVGSvgView');

// Owner (2026-10-14): New session loaded as "Loading projects" beside a small spinner at the top
// left, unlike the app's empty and error states. Defects: a loading state without the empty
// state's glyph and line; a line picked again on a re-render, so it cycles; VoiceOver not told what
// loads; a glyph that rests tilted or lifted, which is how it stays under Reduce Motion.
test('a loading state is an empty state with a resting glyph, one line per mount, and says what loads', async () => {
  const page = (label: string) => <MotionProvider><LoadingState label={label} /></MotionProvider>;
  await render(page('Loading projects'));
  await act(async () => {});
  const state = screen.getByTestId('loading');
  expect(screen.getByLabelText('Loading projects')).toBe(state);
  expect(svgs(state)).toHaveLength(1);
  const line = within(state).getByRole('header').props.children as string;
  expect(LOADING_LOOKS.map(look => look.line)).toContain(line);
  const transform = StyleSheet.flatten(within(state).getByTestId('loading-glyph').props.style).transform as [{ translateY: number }, { rotate: string }];
  expect(transform[0].translateY).toBeCloseTo(0);
  expect(transform[1].rotate).toMatch(/^-?0deg$/);
  for (let render = 0; render < 5; render++) {
    await screen.rerender(page('Loading projects'));
    expect(within(screen.getByTestId('loading')).getByRole('header').props.children).toBe(line);
  }
});
