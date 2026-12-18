import 'expo';
import '../../app/runtime';
import { fireEvent, screen } from '@testing-library/react-native';
import type { HostDataSource } from '@minicode/host';
import { disposeMachineData } from '../../data/sourceData';
import { loadPrefsSync } from '../../data/prefs';
import { launchChat, type ChatWorld } from '../../testing/chatWorld';
import { presentSheets, settle } from '../../testing/home';

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); jest.restoreAllMocks(); });

async function choose(world: ChatWorld, action: string) {
  await world.openChat('auto-release');
  await fireEvent.press(screen.getByRole('button', { name: 'Session actions' }));
  await settle(world.scheduler);
  await presentSheets();
  await fireEvent.press(screen.getByRole('button', { name: action }));
  await settle(world.scheduler);
  await presentSheets();
}

test.each(['Archive', 'Delete'])('%s names the automations delivering into the session and into its sub-sessions', async action => {
  const world = await launchChat({}, { scenario: 'agents' });
  await choose(world, action);
  expect(world.called('automations.links').map(entry => entry.params)).toEqual([{ sessionId: 'auto-release' }]);
  const line = screen.getByText(/runs into this session/);
  expect(line).toHaveTextContent(/Nightly triage/);
  expect(line).toHaveTextContent(/Notes digest/);
  await fireEvent.press(screen.getByRole('button', { name: 'Cancel' }));
  await settle(world.scheduler);
  expect(world.called(action === 'Archive' ? 'sessions.update' : 'sessions.delete')).toHaveLength(0);
});

test.each(['Archive', 'Delete'])('%s stops and says why when the machine cannot name the automations it would pause', async action => {
  const world = await launchChat({}, { scenario: 'agents' });
  const call = world.host.call.bind(world.host);
  jest.spyOn(world.host, 'call').mockImplementation(((method, params, options) => method === 'automations.links'
    ? Promise.reject(new Error('Fake links refusal'))
    : call(method, params, options)) as HostDataSource['call']);
  await choose(world, action);
  expect(screen.getByText('Finding the automations that run into this session failed: Fake links refusal')).toBeTruthy();
  expect(screen.queryByRole('button', { name: 'Cancel' })).toBeNull();
  expect(world.called(action === 'Archive' ? 'sessions.update' : 'sessions.delete')).toHaveLength(0);
});
