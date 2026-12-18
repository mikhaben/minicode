import { Appearance } from 'react-native';
import { palettes } from '@minicode/minibot';
import { colors, setThemeMode, themed } from './tokens';

afterEach(() => { setThemeMode('dark'); });

// Defect: a sheet built once keeps the palette it was first read under, so a switch leaves dark surfaces in the light theme.
test('a themed value and the colors read the chosen palette, spread included', () => {
  const sheet = themed(() => ({ page: { backgroundColor: colors.bg } }));
  setThemeMode('dark');
  expect(sheet.page.backgroundColor).toBe(palettes.dark.bg);
  setThemeMode('light');
  expect(sheet.page.backgroundColor).toBe(palettes.light.bg);
  expect({ ...sheet }.page.backgroundColor).toBe(palettes.light.bg);
  expect(colors.ink).toBe(palettes.light.ink);
});

// Defect: System stays on the last forced scheme, so keyboards and sheets ignore the device.
test('the system choice hands the scheme back to the device', () => {
  const set = jest.spyOn(Appearance, 'setColorScheme');
  setThemeMode('system');
  expect(set).toHaveBeenLastCalledWith('unspecified');
  setThemeMode('light');
  expect(set).toHaveBeenLastCalledWith('light');
  set.mockRestore();
});
