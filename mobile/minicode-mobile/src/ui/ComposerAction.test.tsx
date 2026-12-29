import { act, render, screen } from '@testing-library/react-native';
import { StyleSheet, type ViewProps } from 'react-native';
import { ComposerAction, normalizeHitSlop } from './ComposerAction';

jest.mock('expo', () => {
  const React = jest.requireActual<typeof import('react')>('react');
  const { View } = jest.requireActual<typeof import('react-native')>('react-native');
  return {
    requireOptionalNativeModule: (name: string) => name === 'ComposerAction' ? {} : null,
    requireNativeView: () => function MockComposerAction(props: ViewProps & Record<string, unknown>) {
      return React.createElement(View, { testID: 'native-composer-action', ...props });
    },
  };
});

test('renders the native ComposerAction view with normalized hitSlop, press state and disabled reset', async () => {
  const onPress = jest.fn();
  const view = await render(<ComposerAction
    accessibilityLabel="Send"
    hitSlop={{ top: 8, right: 10, bottom: 10, left: 2 }}
    onPress={onPress}
    style={({ pressed }) => [{ width: 34 }, pressed && { opacity: 0.5 }]}
  />);
  const button = screen.getByTestId('native-composer-action');
  expect(button.props.accessible).toBe(true);
  expect(button.props.accessibilityRole).toBe('button');
  expect(button.props.accessibilityLabel).toBe('Send');
  expect(button.props.accessibilityState).toEqual({ disabled: false });
  expect(button.props.hitSlopTop).toBe(8);
  expect(button.props.hitSlopRight).toBe(10);
  expect(button.props.hitSlopBottom).toBe(10);
  expect(button.props.hitSlopLeft).toBe(2);
  expect(StyleSheet.flatten(button.props.style)).toEqual({ width: 34 });

  await act(async () => {
    button.props.onPressStateChange({ nativeEvent: { pressed: true } });
  });
  expect(StyleSheet.flatten(screen.getByTestId('native-composer-action').props.style)).toEqual({ width: 34, opacity: 0.5 });

  await act(async () => {
    button.props.onActionPress();
  });
  expect(onPress).toHaveBeenCalledTimes(1);

  await view.rerender(<ComposerAction
    accessibilityLabel="Send"
    disabled
    hitSlop={5}
    onPress={onPress}
    style={({ pressed }) => [{ width: 34 }, pressed && { opacity: 0.5 }]}
  />);
  const disabledButton = screen.getByTestId('native-composer-action');
  expect(disabledButton.props.disabled).toBe(true);
  expect(disabledButton.props.hitSlopTop).toBe(5);
  expect(disabledButton.props.hitSlopLeft).toBe(5);
  expect(StyleSheet.flatten(disabledButton.props.style)).toEqual({ width: 34 });
});

test('normalizeHitSlop expands numeric, partial and undefined values', () => {
  expect(normalizeHitSlop(undefined)).toEqual({ top: 0, right: 0, bottom: 0, left: 0 });
  expect(normalizeHitSlop(6)).toEqual({ top: 6, right: 6, bottom: 6, left: 6 });
  expect(normalizeHitSlop({ top: 8, left: 2 })).toEqual({ top: 8, right: 0, bottom: 0, left: 2 });
});
