import 'expo';
import '../app/runtime';
import { act, fireEvent, render, screen } from '@testing-library/react-native';
import type { HostDataSource, HostStatus } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import App from '../../App';
import { navigationRef } from '../app/AppNavigator';
import { loadPrefsSync } from '../data/prefs';
import { disposeMachineData } from '../data/sourceData';
import { presentSheets, settle } from '../testing/home';
import { MOCK_MACHINE, serveDemo, serveMachines } from '../testing/machines';

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

type Scheduler = ReturnType<typeof createManualScheduler>;
async function openProjects(scheduler: Scheduler) {
  await act(async () => { (navigationRef.navigate as (name: string, params: object) => void)('SettingsPage', { page: 'projects' }); });
  await settle(scheduler);
}
/** Gateway: a second machine whose connection can fail. */
function gateway(scheduler: Scheduler) {
  const source = createMockHost({ scenario: 'demo', scheduler, environmentId: 'gateway' });
  let status: HostStatus | undefined;
  const listeners = new Set<(status: HostStatus) => void>();
  const host = Object.create(source, {
    status: { get: () => status ?? source.status },
    onStatus: { value: (listener: (status: HostStatus) => void) => { listeners.add(listener); const off = source.onStatus(listener); return () => { listeners.delete(listener); off(); }; } },
  }) as HostDataSource;
  return { host, fail() { status = { kind: 'failed', reason: 'stopped', message: 'Not reachable' }; for (const listener of [...listeners]) listener(status); } };
}
async function pick(scheduler: Scheduler, name: string) {
  await fireEvent.press(screen.getByRole('button', { name: 'Projects, machine Demo' }));
  await presentSheets();
  await fireEvent.press(screen.getByRole('radio', { name }));
  await settle(scheduler);
}

// Root D19. Defects: a machine picker, label or heading shown while this phone has one machine.
test('one machine hides every picker', async () => {
  const scheduler = createManualScheduler();
  serveDemo(createMockHost({ scenario: 'demo', scheduler }));
  await render(<App />);
  await settle(scheduler);
  expect(screen.getByRole('button', { name: 'All projects, Demo' })).toBeOnTheScreen();
  expect(screen.queryByText('Demo')).not.toBeOnTheScreen();
  await openProjects(scheduler);
  expect(screen.getByRole('header', { name: 'Projects' })).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: /^Projects, machine/ })).not.toBeOnTheScreen();
  expect(screen.getByText('atlas-api')).toBeOnTheScreen();
});

// Root E02, E06 and Lane B's rule (2026-11-02: what a page holds stays readable under its machine's
// banner). Defects: a picked machine that drops loses its projects or nothing says why; an
// unreachable machine offered in the sheet.
test("an offline picked machine keeps its projects under its banner", async () => {
  const scheduler = createManualScheduler();
  const other = gateway(scheduler);
  serveMachines({ [MOCK_MACHINE]: createMockHost({ scenario: 'demo', scheduler }), gateway: other.host }, { [MOCK_MACHINE]: 'Demo', gateway: 'Gateway' });
  await render(<App />);
  await settle(scheduler);
  await openProjects(scheduler);
  await pick(scheduler, 'Gateway');
  expect(screen.getByText('atlas-api')).toBeOnTheScreen();
  await act(async () => { other.fail(); });
  await settle(scheduler);
  expect(screen.getByLabelText(/^Gateway is offline/)).toBeOnTheScreen();
  expect(screen.getByText('atlas-api')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Projects, machine Gateway' }));
  await presentSheets();
  expect(screen.getByRole('radio', { name: 'Gateway' })).toBeDisabled();
  expect(screen.getByText('Offline')).toBeOnTheScreen();
});
