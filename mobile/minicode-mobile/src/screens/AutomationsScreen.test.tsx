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
test('Automations hides the picker with one machine and follows the picked machine', async () => {
  const scheduler = createManualScheduler();
  serveDemo(createMockHost({ scenario: 'demo', scheduler }));
  await render(<App />);
  await settle(scheduler);
  await open(scheduler);
  await pickFromTitle('All projects, Demo');
  expect(screen.queryByRole('header', { name: 'Machine' })).not.toBeOnTheScreen();
  expect(screen.queryByRole('radio', { name: 'Demo' })).not.toBeOnTheScreen();
  await screen.unmount();
  disposeMachineData();

  const several = createManualScheduler();
  serveMachines({ [MOCK_MACHINE]: createMockHost({ scenario: 'demo', scheduler: several }), gateway: createMockHost({ scenario: 'empty', scheduler: several, environmentId: 'gateway' }) }, { [MOCK_MACHINE]: 'Demo', gateway: 'Gateway' });
  noteRecentMachine('gateway');
  await render(<App />);
  await settle(several);
  await open(several);
  expect(screen.getByRole('button', { name: 'All projects, Gateway' })).toBeOnTheScreen();
  await pickFromTitle('All projects, Gateway');
  expect(screen.getByRole('header', { name: 'Machine' })).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('radio', { name: 'Demo' }));
  await settle(several);
  expect(screen.getByRole('button', { name: 'All projects, Demo' })).toBeOnTheScreen();
});
