import 'expo';
import '../app/runtime';
import { StyleSheet, Text } from 'react-native';
import { act, render, screen } from '@testing-library/react-native';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { APPEARANCE_DOC } from '@minicode/core';
import { DEFAULT_APPEARANCE, deriveTheme } from '@minicode/theme';
import App from '../../App';
import { ThemeProvider, useTheme } from './ThemeProvider';
import { loadPrefsSync, updatePrefs } from '../data/prefs';
import { serveDemo } from '../testing/machines';
import { disposeSessionIndexes } from '../data/sessionIndex';

afterEach(() => disposeSessionIndexes());

const violet = { hue: 222, saturation: 42, lightness: 11, accent: '#8b5cf6' };

function Probe() {
  const theme = useTheme();
  return <Text testID="probe">{`${theme.bg} ${theme.accent}`}</Text>;
}

// Root D17. Defect: tokens fixed at launch, or read from a machine instead of this iPhone's tint.
test("tokens follow this iPhone's tint, defaults until it has one, and no machine's appearance document", async () => {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  serveDemo(source);
  await act(async () => { await source.call('client.document.set', { key: APPEARANCE_DOC, value: violet }); scheduler.advance(0); });
  await render(<ThemeProvider><Probe /></ThemeProvider>);
  await act(() => scheduler.advance(0));
  const defaults = deriveTheme(DEFAULT_APPEARANCE);
  expect(screen.getByTestId('probe')).toHaveTextContent(`${defaults.bg} ${defaults.accent}`);
  await act(async () => { updatePrefs({ appearance: violet }); });
  const tinted = deriveTheme(violet);
  expect(screen.getByTestId('probe')).toHaveTextContent(`${tinted.bg} ${tinted.accent}`);
});

function titleColor(name: string) {
  return (StyleSheet.flatten(screen.getByRole('header', { name }).props.style) as { color: string }).color;
}

// Root D17. Defect: the app's screens read a tint other than the one the theme provider holds.
test("the app's screens draw with this iPhone's tint", async () => {
  const scheduler = createManualScheduler();
  serveDemo(createMockHost({ scenario: 'demo', scheduler }));
  loadPrefsSync();
  updatePrefs({ appearance: violet });
  await render(<App />);
  await act(() => scheduler.advance(0));
  expect(titleColor('Home')).toBe(deriveTheme(violet).text);
});
