import { act, fireEvent, render, screen } from '@testing-library/react-native';
import type { MachineStorage } from '@minicode/protocol';
import * as machineList from '../data/machineList';
import * as machinesData from '../data/machines';
import { ConnectionBannerOverlay, useConnectionBanner } from './ConnectionBanner';

afterEach(() => { jest.restoreAllMocks(); });

const GIB = 1024 ** 3;
function Page() { useConnectionBanner(['studio']); return null; }

function machineAt(level: MachineStorage['level'], availableBytes: number, bootId = 'boot-1') {
  jest.spyOn(machineList, 'savedMachines').mockReturnValue([{ environmentId: 'studio', baseUrl: 'http://studio.invalid', name: 'Studio', state: 'paired', history: [] }]);
  jest.spyOn(machinesData, 'useMachineStates').mockReturnValue([{ machine: 'studio', name: 'Studio', state: { kind: 'connected' } }]);
  jest.spyOn(machinesData, 'shownMachineState').mockReturnValue({ kind: 'connected' });
  jest.spyOn(machinesData, 'machineDisk').mockReturnValue({ bootId, storage: { level, availableBytes, totalBytes: 926 * GIB, lowBytes: 25 * GIB, criticalBytes: 2 * GIB } });
}

test('a full disk shows its card with the free space, the limit and the ask, and offers no dismiss', async () => {
  machineAt('critical', Math.round(1.4 * GIB));
  await render(<><Page /><ConnectionBannerOverlay /></>);
  const card = screen.getByLabelText('Disk full on Studio. 1.4 GB free of 926 GB. New worktrees and automation runs are paused below 2 GB. Free space to continue.');
  expect(card).toBeTruthy();
  expect(screen.queryByRole('button', { name: /Dismiss/ })).toBeNull();
});

test('a low disk warns until dismissed for that boot', async () => {
  machineAt('low', 18 * GIB, 'boot-low');
  await render(<><Page /><ConnectionBannerOverlay /></>);
  expect(screen.getByLabelText(/^Disk almost full on Studio\. 18 GB free of 926 GB/)).toBeTruthy();
  await act(async () => { fireEvent.press(screen.getByRole('button', { name: 'Dismiss: Disk almost full on Studio' })); });
  expect(screen.queryByLabelText(/Disk almost full/)).toBeNull();
});

test('a machine with room shows no disk card', async () => {
  machineAt('ok', 300 * GIB);
  await render(<><Page /><ConnectionBannerOverlay /></>);
  expect(screen.queryByTestId('banner-overlay')).toBeNull();
});

test('an offline machine shows no disk card from its last reading', async () => {
  machineAt('critical', Math.round(1.4 * GIB));
  jest.spyOn(machinesData, 'shownMachineState').mockReturnValue({ kind: 'offline' });
  await render(<><Page /><ConnectionBannerOverlay /></>);
  expect(screen.queryByLabelText(/Disk full on Studio/)).toBeNull();
});
