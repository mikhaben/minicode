import 'expo';
import '../app/runtime';
import { fireEvent, render, screen, within } from '@testing-library/react-native';
import * as hostRuntime from '../app/hostRuntime';
import * as machineList from '../data/machineList';
import { Unreachable } from './MachineGate';

afterEach(() => jest.restoreAllMocks());

// Owner report (2026-10-13): "Sessions keep running on the machine." on Global MCP, a page without
// sessions. Defects: the sessions line on a page that lists none or missing where sessions are,
// a state without the action that brings the machine back, or an action that does something else.
test('the unreachable state says sessions keep running only where asked, and its one action brings the machine back', async () => {
  const connect = jest.spyOn(machineList, 'connectMachine').mockImplementation(() => {});
  const retry = jest.spyOn(hostRuntime, 'reconnectMachine').mockImplementation(() => {});
  await render(<Unreachable machineKey="mac" machineName="mac-pro" state={{ kind: 'disconnected' }} />);
  const page = within(screen.getByTestId('empty-unreachable'));
  expect(page.getByRole('header', { name: 'Disconnected from mac-pro' })).toBeOnTheScreen();
  expect(page.queryByText('Sessions keep running on the machine.')).not.toBeOnTheScreen();
  expect(page.getAllByRole('button')).toHaveLength(1);
  await fireEvent.press(page.getByRole('button', { name: 'Connect' }));
  expect(connect).toHaveBeenCalledWith('mac');

  await screen.rerender(<Unreachable sessions machineKey="mac" machineName="mac-pro" state={{ kind: 'disconnected' }} />);
  expect(screen.getByText('Sessions keep running on the machine.')).toBeOnTheScreen();

  await screen.rerender(<Unreachable machineKey="mac" machineName="mac-pro" state={{ kind: 'offline', attempt: 2 }} />);
  const offline = within(screen.getByTestId('empty-unreachable'));
  expect(offline.getByRole('header', { name: 'mac-pro isn’t answering' })).toBeOnTheScreen();
  expect(offline.getAllByRole('button')).toHaveLength(1);
  await fireEvent.press(offline.getByRole('button', { name: 'Retry' }));
  expect(retry).toHaveBeenCalledWith('mac');
});

test('the unreachable state names a backend that is down or a machine it cannot reach, and what to do, instead of saying it is napping', async () => {
  const retry = jest.spyOn(hostRuntime, 'reconnectMachine').mockImplementation(() => {});
  await render(<Unreachable machineKey="mac" machineName="mac-pro" state={{ kind: 'offline', attempt: 2, cause: 'gateway' }} />);
  const gateway = within(screen.getByTestId('empty-unreachable'));
  expect(gateway.getByRole('header', { name: 'mac-pro’s backend isn’t running' })).toBeOnTheScreen();
  expect(gateway.getByText('Start it on that machine.')).toBeOnTheScreen();
  await fireEvent.press(gateway.getByRole('button', { name: 'Retry' }));
  expect(retry).toHaveBeenCalledWith('mac');

  await screen.rerender(<Unreachable machineKey="mac" machineName="mac-pro" state={{ kind: 'offline', attempt: 2, cause: 'tailnet' }} />);
  expect(screen.getByRole('header', { name: 'Can’t reach mac-pro' })).toBeOnTheScreen();
  expect(screen.getByText('Check that Tailscale is connected on this iPhone.')).toBeOnTheScreen();

  await screen.rerender(<Unreachable machineKey="mac" machineName="mac-pro" state={{ kind: 'offline', attempt: 2, cause: 'unreachable' }} />);
  expect(screen.getByRole('header', { name: 'Can’t reach mac-pro' })).toBeOnTheScreen();
  expect(screen.queryByText(/napping/)).not.toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Retry' })).toBeOnTheScreen();
});
