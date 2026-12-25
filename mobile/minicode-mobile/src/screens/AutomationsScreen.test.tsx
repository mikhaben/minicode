import 'expo';
import '../app/runtime';
import { act, fireEvent, render, screen } from '@testing-library/react-native';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import App from '../../App';
import { navigationRef } from '../app/AppNavigator';
import { noteRecentMachine } from '../data/machines';
import { loadPrefsSync } from '../data/prefs';
import { disposeMachineData } from '../data/sourceData';
import { presentSheets, settle } from '../testing/home';
import { MOCK_MACHINE, serveDemo, serveMachines } from '../testing/machines';

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

const PAGE = 'Automations';
async function open(scheduler: ReturnType<typeof createManualScheduler>) {
  await act(async () => { (navigationRef.navigate as (name: string) => void)(PAGE); });
  await settle(scheduler);
}
async function pickFromTitle(label: string) {
  await fireEvent.press(screen.getByRole('button', { name: label }));
  await presentSheets();
}

// Root D19, D21 (C-I-SETTINGS). Defects: a machine choice offered with one machine, the page opening
// on another machine than the most recent session's, or a picked machine the list does not follow.
test('Automations has no project picker, hides the machine picker with one machine, and switches machines with several', async () => {
  const scheduler = createManualScheduler();
  serveDemo(createMockHost({ scenario: 'demo', scheduler }));
  await render(<App />);
  await settle(scheduler);
  await open(scheduler);
  expect(screen.getByRole('header', { name: 'Automations' })).toBeOnTheScreen();
  expect(screen.queryByText('All projects')).not.toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: /^All projects/ })).not.toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: /^Automations, machine/ })).not.toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Review recent changes' })).toBeOnTheScreen();
  await screen.unmount();
  disposeMachineData();

  const several = createManualScheduler();
  serveMachines({ [MOCK_MACHINE]: createMockHost({ scenario: 'demo', scheduler: several }), gateway: createMockHost({ scenario: 'empty', scheduler: several, environmentId: 'gateway' }) }, { [MOCK_MACHINE]: 'Demo', gateway: 'Gateway' });
  noteRecentMachine('gateway');
  await render(<App />);
  await settle(several);
  await open(several);
  expect(screen.getByRole('button', { name: 'Automations, machine Gateway' })).toBeOnTheScreen();
  expect(screen.queryByText('All projects')).not.toBeOnTheScreen();
  expect(screen.getByTestId('empty-automations')).toBeOnTheScreen();
  await pickFromTitle('Automations, machine Gateway');
  expect(screen.getByRole('header', { name: 'Machine' })).toBeOnTheScreen();
  expect(screen.queryByText('All projects')).not.toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('radio', { name: 'Demo' }));
  await settle(several);
  expect(screen.getByRole('button', { name: 'Automations, machine Demo' })).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Review recent changes' })).toBeOnTheScreen();
});
