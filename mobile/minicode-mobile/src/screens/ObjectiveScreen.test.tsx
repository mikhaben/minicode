import 'expo';
import '../app/runtime';
import { act, fireEvent, screen } from '@testing-library/react-native';
import { fireGestureHandler, getByGestureTestId } from 'react-native-gesture-handler/jest-utils';
import type { TapGesture } from 'react-native-gesture-handler';
import { navigationRef } from '../app/AppNavigator';
import { disposeMachineData } from '../data/sourceData';
import { loadPrefsSync } from '../data/prefs';
import { closeSheet } from '../sheets/sheetContext';
import { DEMO } from '../testing/chat';
import { launchChat, type ChatWorld } from '../testing/chatWorld';
import { presentSheets, settle } from '../testing/home';


beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(async () => {
  await act(async () => closeSheet());
  disposeMachineData();
  jest.runOnlyPendingTimers();
  jest.useRealTimers();
});

/** Taps a button, then lets the sheet or page it opens present. */
async function tap(world: ChatWorld, name: string) {
  await fireEvent.press(screen.getAllByRole('button', { name }).at(-1)!);
  await settle(world.scheduler);
  await presentSheets();
  await settle(world.scheduler);
}

// D107. Defects: Attach › Objective opens a list with nothing in it or skips the list once there
// is one, the bubble shows without objectives or keeps a count at one, its sheet doesn't lead
// with New objective, or an edit or delete misses the session commands.
test('Attach and the objectives bubble lead to the editor, which refuses an oversized objective and adds, edits and deletes through session commands', async () => {
  const world = await launchChat();
  const status = world.source.status;
  if (status.kind !== 'open') throw new Error('Expected the fixture machine to be open');
  status.welcome.capabilities = [];
  await act(async () => navigationRef.navigate('Chat', { machine: DEMO, sessionId: 'session-2', projectId: 'project-notes' }));
  await settle(world.scheduler);
  expect(screen.queryByTestId('objective-bubble')).toBeNull();
  await tap(world, 'Attach');
  await tap(world, 'Objective');
  expect(navigationRef.getCurrentRoute()).toMatchObject({ name: 'Objective', params: { sessionId: 'session-2' } });
  await fireEvent.changeText(screen.getByLabelText('Objective'), '😀'.repeat(8001));
  expect(screen.getByText('objectives_chars=8000, asked for 8001')).toBeTruthy();
  expect(screen.getByRole('button', { name: 'Done' })).toBeDisabled();
  expect(world.called('sessions.addObjective')).toHaveLength(0);
  await fireEvent.changeText(screen.getByLabelText('Objective'), '  Keep context\r\nacross compaction  ');
  await fireEvent.press(screen.getByRole('button', { name: 'Done' }));
  await settle(world.scheduler);
  expect(world.called('sessions.addObjective')[0]?.params).toEqual({ sessionId: 'session-2', text: 'Keep context\nacross compaction' });
  expect(navigationRef.getCurrentRoute()?.name).toBe('Chat');
  expect(screen.getByTestId('objective-bubble').props.accessibilityLabel).toBe('Objectives, 1');
  expect(screen.queryByTestId('objective-bubble-count')).toBeNull();
  expect(screen.queryByTestId('agent-bubble')).toBeNull();
  await act(async () => { fireGestureHandler<TapGesture>(getByGestureTestId('objective-bubble tap')); });
  await presentSheets(); await settle(world.scheduler);
  const rows = screen.getAllByRole('button').map(row => row.props.accessibilityLabel as string);
  expect(rows.indexOf('New objective')).toBe(rows.indexOf('Keep context\nacross compaction') - 1);
  await tap(world, 'Keep context\nacross compaction');
  const params = navigationRef.getCurrentRoute()?.params as { objectiveId: string };
  expect(params.objectiveId).toMatch(/^obj-/);
  await fireEvent.changeText(screen.getByLabelText('Objective'), 'Changed objective');
  await fireEvent.press(screen.getByRole('button', { name: 'Done' }));
  await settle(world.scheduler);
  expect(world.called('sessions.updateObjective')[0]?.params).toEqual({ sessionId: 'session-2', objectiveId: params.objectiveId, text: 'Changed objective' });

  await act(async () => { await world.source.call('sessions.addObjective', { sessionId: 'session-2', text: 'Second objective' }); });
  await settle(world.scheduler);
  expect(screen.getByTestId('objective-bubble-count')).toHaveTextContent('2');
  await tap(world, 'Attach');
  await tap(world, 'Objective');
  expect(navigationRef.getCurrentRoute()?.name).toBe('Chat');
  await tap(world, 'New objective');
  expect(navigationRef.getCurrentRoute()).toMatchObject({ name: 'Objective', params: { machine: DEMO, sessionId: 'session-2' } });
  expect(navigationRef.getCurrentRoute()?.params).not.toHaveProperty('objectiveId');
  await act(async () => { navigationRef.goBack(); });
  await settle(world.scheduler);

  await act(async () => navigationRef.navigate('Objective', { machine: DEMO, sessionId: 'session-2', objectiveId: params.objectiveId }));
  await settle(world.scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Delete' }));
  await settle(world.scheduler);
  expect(world.called('sessions.removeObjective')[0]?.params).toEqual({ sessionId: 'session-2', objectiveId: params.objectiveId });
  expect(screen.getByTestId('objective-bubble').props.accessibilityLabel).toBe('Objectives, 1');
  expect(screen.queryByTestId('objective-bubble-count')).toBeNull();
});
