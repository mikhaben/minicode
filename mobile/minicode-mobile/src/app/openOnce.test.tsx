import 'expo';
import './runtime';
import { AppState } from 'react-native';
import { act, fireEvent, render, screen } from '@testing-library/react-native';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { serveDemo } from '../testing/machines';
import App from '../../App';
import { openDemo, swipeBack } from '../testing/navigation';
import { pump } from '../testing/home';
import { disposeMachineData } from '../data/sourceData';
import { updatePrefs } from '../data/prefs';
import { navigationRef, openAutomation } from './AppNavigator';
import { runBannerAction } from '../ui/ConnectionBanner';

const mockedCurrentState = Object.getOwnPropertyDescriptor(AppState, 'currentState')!;
beforeEach(() => { updatePrefs({ undoSend: false }); Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true, writable: true }); });
afterEach(() => { disposeMachineData(); Object.defineProperty(AppState, 'currentState', mockedCurrentState); });

function routes() {
  return navigationRef.getRootState()?.routes ?? [];
}

function stack(): string[] {
  return routes().map(route => route.name);
}

async function home() {
  const scheduler = createManualScheduler();
  serveDemo(createMockHost({ scenario: 'demo', scheduler }));
  await render(<App />);
  await pump(scheduler);
  return scheduler;
}

test('a burst of taps on Home + opens one New session page, and + works again after going back', async () => {
  const scheduler = await home();
  const fab = screen.getByRole('button', { name: 'New session' });
  await fireEvent.press(fab);
  await fireEvent.press(fab);
  await fireEvent.press(fab);
  await pump(scheduler);
  expect(stack()).toEqual(['Home', 'NewSession']);
  await swipeBack(); await pump(scheduler);
  expect(stack()).toEqual(['Home']);
  await fireEvent.press(screen.getByRole('button', { name: 'New session' }));
  await pump(scheduler);
  expect(stack()).toEqual(['Home', 'NewSession']);
});

test('Notes then Settings tapped before Notes covers Home opens Notes only', async () => {
  const scheduler = await home();
  const notes = screen.getByRole('button', { name: 'Notes' });
  const settings = screen.getByRole('button', { name: 'Settings' });
  await fireEvent.press(notes);
  await fireEvent.press(settings);
  await pump(scheduler);
  expect(stack()).toEqual(['Home', 'Notes']);
});

test('Settings → Machines → a machine still opens page after page', async () => {
  const scheduler = await home();
  await openDemo();
  await pump(scheduler);
  expect(stack()).toEqual(['Home', 'Settings', 'SettingsPage', 'Machine']);
});

test('a burst on a banner Add button opens one Pair page; different pages from outside still stack', async () => {
  const scheduler = await home();
  await act(async () => { runBannerAction('add', 'demo'); runBannerAction('add', 'demo'); });
  await pump(scheduler);
  expect(stack()).toEqual(['Home', 'Pair']);
  await act(async () => { openAutomation('demo', 'first'); openAutomation('demo', 'second'); });
  expect(routes().slice(2).map(route => route.params)).toEqual([{ machine: 'demo', id: 'first' }, { machine: 'demo', id: 'second' }]);
});
