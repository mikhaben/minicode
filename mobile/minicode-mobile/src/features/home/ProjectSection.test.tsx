import { fireEvent, render, screen, within } from '@testing-library/react-native';
import type { ConnectionState } from '@minicode/core';
import { ProjectSection } from './ProjectSection';
import { MachineInfoSheet } from '../../sheets/MachineInfoSheet';
import { openSheet } from '../../sheets/sheetContext';

const mockMachines = [
  { machine: 'studio', name: 'Studio', state: { kind: 'connected' } as ConnectionState },
  { machine: 'air', name: 'Air', state: { kind: 'connecting', progress: 'Reconnecting' } as ConnectionState },
  { machine: 'server', name: 'Server', state: { kind: 'disconnected' } as ConnectionState },
  { machine: 'desk', name: 'Desk', state: { kind: 'needs-sign-in' } as ConnectionState },
];

jest.mock('../../data/machines', () => ({
  useMachineStates: (machines: string[]) => machines.map(machine => mockMachines.find(view => view.machine === machine)),
  useMachineState: (machine: string) => mockMachines.find(view => view.machine === machine),
  useMachines: () => mockMachines.map(view => ({ environmentId: view.machine, icon: 'rocket' })),
}));
jest.mock('../../sheets/sheetContext', () => ({ openSheet: jest.fn() }));
jest.mock('../../ui/Icon', () => ({ Icon: ({ name }: { name: string }) => {
  const { Text } = jest.requireActual<typeof import('react-native')>('react-native');
  return <Text testID={`icon-${name}`} />;
} }));

test.each([3, 4])('a project with %i machines keeps up to three marks and unites four', async count => {
  const machines = mockMachines.slice(0, count).map(view => view.machine);
  await render(<ProjectSection group="repo" machine="studio" machineName="Studio" machineKeys={JSON.stringify(machines)} title="Shop" total={4}
    needs={0} working={0} done={0} collapsed={false} first />);
  if (count === 3) {
    expect(screen.getAllByRole('button', { name: /^(Studio|Air|Server),/ })).toHaveLength(3);
    expect(screen.getAllByTestId('icon-rocket')).toHaveLength(3);
    return;
  }
  expect(screen.getAllByRole('button', { name: /^(Studio|Air|Server|Desk),/ })).toHaveLength(1);
  const united = screen.getByRole('button', { name: 'Studio, Online; Air, Reconnecting…; Server, Disconnected; Desk, Needs sign-in' });
  expect(within(united).getByTestId('icon-laptop')).toBeOnTheScreen();
  expect(screen.queryByTestId('icon-rocket')).not.toBeOnTheScreen();
  const stopPropagation = jest.fn();
  await fireEvent.press(united, { stopPropagation });
  expect(stopPropagation).toHaveBeenCalledTimes(1);
  expect(openSheet).toHaveBeenCalledWith('machine-info', { machines });
});

test('the united machine sheet keeps machine order, icons and individual status dots', async () => {
  await render(<MachineInfoSheet machines={mockMachines.map(view => view.machine)} resolve={jest.fn()} data={undefined} />);
  expect(screen.getAllByLabelText(/^(Studio|Air|Server|Desk),/).map(node => node.props.accessibilityLabel)).toEqual([
    'Studio, Online', 'Air, Reconnecting…', 'Server, Disconnected', 'Desk, Needs sign-in',
  ]);
  expect(screen.getAllByTestId(/^dot-/).map(node => node.props.testID)).toEqual(['dot-on', 'dot-pending', 'dot-off', 'dot-failed']);
  expect(screen.getAllByTestId('icon-rocket')).toHaveLength(4);
});
