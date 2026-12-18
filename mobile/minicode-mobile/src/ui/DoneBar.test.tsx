import { StyleSheet } from 'react-native';
import { render, screen } from '@testing-library/react-native';
import * as SafeArea from 'react-native-safe-area-context';
import * as Keyboard from 'react-native-keyboard-controller';
import { DoneBar } from './DoneBar';
import { Fab } from './Fab';

afterEach(() => jest.restoreAllMocks());

// Defect: the editors' Done floats on its own bottom line instead of the FAB's and the composer's.
test('save Done floats where the FAB does when closed and yields to the keyboard accessory when typing', async () => {
  jest.spyOn(SafeArea, 'useSafeAreaInsets').mockReturnValue({ top: 44, bottom: 34, left: 0, right: 0 });
  const keyboard = jest.spyOn(Keyboard, 'useKeyboardState').mockReturnValue(false);
  const view = await render(<><DoneBar onPress={() => {}} /><Fab label="New session" onPress={() => {}} /></>);
  const fabBottom = StyleSheet.flatten(screen.getByRole('button', { name: 'New session' }).props.style).bottom;
  // 13 pt above the home indicator, which iOS draws in the bottom 13 pt of the 34 pt safe area.
  expect(fabBottom).toBe(26);
  expect(screen.getByTestId('done-bar-actions')).toHaveStyle({ bottom: fabBottom });
  expect(screen.getByTestId('done-bar-dock')).toHaveStyle({ position: 'absolute', bottom: 0, height: 26 + 50 + 10 });
  expect(screen.getByRole('button', { name: 'Done' })).toBeOnTheScreen();
  keyboard.mockReturnValue(true);
  await view.rerender(<DoneBar onPress={() => {}} />);
  expect(screen.queryByRole('button', { name: 'Done' })).not.toBeOnTheScreen();
  expect(screen.queryByTestId('done-bar-dock')).not.toBeOnTheScreen();
});
