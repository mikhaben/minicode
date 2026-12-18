import 'expo';
import '../app/runtime';
import { act, render, screen } from '@testing-library/react-native';
import { DEFAULT_APPEARANCE, deriveTheme } from '@minicode/theme';
import { ThemeProvider } from '../theme/ThemeProvider';
import { loadPrefsSync, updatePrefs } from '../data/prefs';
import { Fab } from './Fab';

beforeEach(() => { loadPrefsSync(); });

const drawsIn = (color: string) => JSON.stringify(screen.toJSON()).includes(`"color":"${color}"`);

test('with the white accent the FAB is light glass with the dark icon the send button uses', async () => {
  await act(async () => { updatePrefs({ appearance: DEFAULT_APPEARANCE }); });
  await render(<ThemeProvider><Fab label="New session" onPress={() => {}} /></ThemeProvider>);
  const theme = deriveTheme(DEFAULT_APPEARANCE);
  expect(screen.getByTestId('fab-light-glass')).toBeOnTheScreen();
  expect(drawsIn(theme.onAccent)).toBe(true);
});

test('with a coloured accent the FAB keeps its tinted glass and light icon', async () => {
  const blue = { ...DEFAULT_APPEARANCE, accent: '#4da3f5' };
  await act(async () => { updatePrefs({ appearance: blue }); });
  await render(<ThemeProvider><Fab label="New session" onPress={() => {}} /></ThemeProvider>);
  expect(screen.queryByTestId('fab-light-glass')).not.toBeOnTheScreen();
  expect(drawsIn(deriveTheme(blue).text)).toBe(true);
});
