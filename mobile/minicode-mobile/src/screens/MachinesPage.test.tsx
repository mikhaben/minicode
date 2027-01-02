import 'expo';
import '../app/runtime';
import { act, fireEvent, render, screen } from '@testing-library/react-native';
import * as Clipboard from 'expo-clipboard';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import App from '../../App';
import { navigationRef } from '../app/AppNavigator';
import { loadPrefsSync } from '../data/prefs';
import { disposeMachineData } from '../data/sourceData';
import { settle } from '../testing/home';
import { serveDemo } from '../testing/machines';

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

test('debug header copies the same machine report and restores its icon after two seconds', async () => {
  const scheduler = createManualScheduler();
  serveDemo(createMockHost({ scenario: 'demo', scheduler }));
  await render(<App />);
  await settle(scheduler);
  await act(async () => { navigationRef.navigate('SettingsPage', { page: 'machines' }); });
  await settle(scheduler);
  expect(screen.queryByText('Copy debug info')).toBeNull();
  await fireEvent.press(screen.getByRole('button', { name: 'Copy debug info' }));
  await act(async () => { await Promise.resolve(); });
  expect(Clipboard.setStringAsync).toHaveBeenCalledWith(expect.stringContaining('Minicode'));
  expect(screen.getByRole('button', { name: 'Copied debug info' })).toBeOnTheScreen();
  await act(async () => { jest.advanceTimersByTime(2000); });
  expect(screen.getByRole('button', { name: 'Copy debug info' })).toBeOnTheScreen();
});

test('Machines keeps jobs on each machine and pins Add a machine to the bottom of the page', async () => {
  const scheduler = createManualScheduler();
  serveDemo(createMockHost({ scenario: 'demo', scheduler }));
  await render(<App />);
  await settle(scheduler);
  await act(async () => { navigationRef.navigate('SettingsPage', { page: 'machines' }); });
  await settle(scheduler);
  expect(screen.queryByRole('button', { name: 'Jobs' })).toBeNull();
  expect(screen.getByTestId('machines-pairing')).toHaveStyle({ marginTop: 'auto' });
  await fireEvent.press(screen.getByRole('button', { name: 'Add a machine' }));
  await settle(scheduler);
  expect(navigationRef.getCurrentRoute()).toMatchObject({ name: 'Pair', params: { mode: 'add' } });
});
