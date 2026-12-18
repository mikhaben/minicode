import 'expo';
import '../app/runtime';
import { act, render } from '@testing-library/react-native';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import App from '../../App';
import { updatePrefs, loadPrefsSync } from '../data/prefs';
import { disposeMachineData } from '../data/sourceData';
import { settle } from '../testing/home';
import { MOCK_MACHINE, serveMachines } from '../testing/machines';
import { widgetStorage } from '../testing/widgetStorage';
import type { WidgetSnapshot } from './snapshot';

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); widgetStorage.values.clear(); widgetStorage.reloads = 0; });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

const written = () => JSON.parse(widgetStorage.values.get('snapshot') ?? 'null') as WidgetSnapshot | null;

// Plan task 2.3 and its audit. Defects: no snapshot once the feeds load, a machine removed while the
// app runs still shown (the writer never follows the machine list), a write without a reload, or a
// rewrite and reload when only the time changed (review finding 2).
test('the app writes the widget snapshot for its paired machines and follows the machine list', async () => {
  const scheduler = createManualScheduler();
  const first = createMockHost({ scenario: 'demo', scheduler });
  const second = createMockHost({ scenario: 'demo', scheduler, environmentId: 'gateway' });
  serveMachines({ [MOCK_MACHINE]: first, gateway: second }, { [MOCK_MACHINE]: 'Demo', gateway: 'Gateway' });
  await render(<App />);
  await settle(scheduler);
  await act(async () => { jest.advanceTimersByTime(600); });
  const both = written();
  expect(both).toMatchObject({ v: 1, paired: true });
  expect(both!.machines.map(machine => machine.id).sort()).toEqual([MOCK_MACHINE, 'gateway'].sort());
  expect(new Set(both!.sessions.map(session => session.machine))).toEqual(new Set([MOCK_MACHINE, 'gateway']));
  expect(widgetStorage.reloads).toBeGreaterThan(0);

  const reloads = widgetStorage.reloads;
  await act(async () => { jest.advanceTimersByTime(60_000); updatePrefs(prefs => ({ machines: [...prefs.machines] })); });
  await settle(scheduler);
  await act(async () => { jest.advanceTimersByTime(600); });
  expect(widgetStorage.reloads).toBe(reloads);
  expect(written()!.writtenAt).toBe(both!.writtenAt);

  await act(async () => { updatePrefs(prefs => ({ machines: prefs.machines.filter(machine => machine.environmentId !== 'gateway') })); });
  await settle(scheduler);
  await act(async () => { jest.advanceTimersByTime(600); });
  expect(written()!.machines.map(machine => machine.id)).toEqual([MOCK_MACHINE]);
  expect(written()!.sessions.every(session => session.machine === MOCK_MACHINE)).toBe(true);
});
