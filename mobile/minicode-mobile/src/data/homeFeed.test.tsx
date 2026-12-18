import 'expo';
import '../app/runtime';
import { act, render } from '@testing-library/react-native';
import { AppState } from 'react-native';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import App from '../../App';
import { counted, settle } from '../testing/home';
import { MOCK_MACHINE, serveMachines } from '../testing/machines';
import { loadPrefsSync } from './prefs';
import { disposeMachineData } from './sourceData';


beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

/** Every `change` listener the app registered on AppState hears `state`. */
function appState(state: 'active' | 'background') {
  for (const [event, listener] of jest.mocked(AppState.addEventListener).mock.calls) if (event === 'change') (listener as (next: string) => void)(state);
}

// I-D3, root D18. Defects: a foreground or a reconnect opens another sessions.list for a project
// without closing the last, or the feed drops one machine's lists when another reconnects.
test('repeated foreground and reconnect keep one sessions.list subscription per project per machine', async () => {
  const scheduler = createManualScheduler();
  const first = createMockHost({ scenario: 'demo', scheduler });
  const second = createMockHost({ scenario: 'demo', scheduler, environmentId: 'gateway' });
  const machines = [counted(first), counted(second)];
  serveMachines({ [MOCK_MACHINE]: machines[0]!.host, gateway: machines[1]!.host });
  await render(<App />);
  await settle(scheduler);
  const projects = (await first.call('projects.list', {})).length;
  expect(machines.map(machine => machine.open('sessions.list'))).toEqual([projects, projects]);
  for (let round = 0; round < 3; round++) {
    await act(async () => { appState('background'); appState('active'); });
    await settle(scheduler);
    for (const source of [first, second]) {
      await act(async () => { source.simulateReconnect(); jest.advanceTimersByTime(16); });
      await settle(scheduler);
    }
  }
  expect(machines.map(machine => machine.open('sessions.list'))).toEqual([projects, projects]);
});
