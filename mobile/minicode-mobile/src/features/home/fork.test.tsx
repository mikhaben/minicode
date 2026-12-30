import 'expo';
import '../../app/runtime';
import { fireEvent, screen } from '@testing-library/react-native';
import { disposeMachineData } from '../../data/sourceData';
import { loadPrefsSync } from '../../data/prefs';
import { launchChat } from '../../testing/chatWorld';
import { presentSheets, settle } from '../../testing/home';
import { navigationRef } from '../../app/AppNavigator';

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

test('Chat menu forks an idle chat and opens the new fork while leaving the original untouched', async () => {
  const world = await launchChat();
  await world.openChat('session-3');
  await fireEvent.press(screen.getByRole('button', { name: 'Session actions' }));
  await presentSheets();
  await settle(world.scheduler);

  const forkButton = screen.getByRole('button', { name: 'Fork chat' });
  expect(forkButton).toBeEnabled();
  await fireEvent.press(forkButton);
  await settle(world.scheduler);

  const forkCall = world.called('sessions.fork').at(-1);
  expect(forkCall?.params).toEqual({ sessionId: 'session-3' });
  const route = navigationRef.getCurrentRoute();
  expect(route?.name).toBe('Chat');
  expect((route?.params as { sessionId?: string })?.sessionId).not.toBe('session-3');
});

test('Chat menu disables Fork chat while the chat waits on input', async () => {
  const world = await launchChat();
  await world.openChat('session-rich');
  await fireEvent.press(screen.getByRole('button', { name: 'Session actions' }));
  await presentSheets();
  await settle(world.scheduler);

  const forkButton = screen.getByRole('button', { name: 'Fork chat' });
  expect(forkButton).toBeDisabled();
});

test('Chat menu disables Fork chat while a message is in its Undo window', async () => {
  const world = await launchChat();
  await world.source.call('sessions.send', { sessionId: 'session-3', text: 'Pending', undoMs: 5000 }, { commandId: 'undo-hold' });
  await world.openChat('session-3');
  await fireEvent.press(screen.getByRole('button', { name: 'Session actions' }));
  await presentSheets();
  await settle(world.scheduler);

  const forkButton = screen.getByRole('button', { name: 'Fork chat' });
  expect(forkButton).toBeDisabled();
});

test('Chat menu omits Fork chat on an empty chat', async () => {
  const world = await launchChat();
  const created = await world.source.call('sessions.create', {
    projectId: 'project-atlas',
    harness: 'claude',
    model: 'claude:opus-5-5',
    runtimeMode: 'supervised',
  }, { commandId: 'empty-chat' });
  await world.openChat(created.sessionId, 'project-atlas');
  await fireEvent.press(screen.getByRole('button', { name: 'Session actions' }));
  await presentSheets();
  await settle(world.scheduler);

  expect(screen.queryByRole('button', { name: 'Fork chat' })).toBeNull();
});

test('Chat menu disables Fork chat while a native subagent awaits an interaction', async () => {
  const world = await launchChat({
    'native-wait': () => ({
      app: 'minicode',
      projectId: 'project-minicode',
      revision: 1,
      status: 'idle',
      createdAt: 1,
      updatedAt: 1,
      session: {
        id: 'native-wait',
        harness: 'claude',
        model: 'claude:opus-5-5',
        modelSettings: {},
        runtimeMode: 'supervised',
        title: 'claude · Native wait',
        cwd: '/tmp/minicode',
        nativeAgents: [{
          id: 'na-1',
          name: 'Worker',
          profile: 'stop_only',
          availability: 'addressable',
          interactions: [{
            requestId: 'req-1',
            kind: 'approval',
            title: 'Run tests',
            executionId: 'exec-1',
          }],
        }],
        blocks: [
          { id: 'u1', role: 'user', text: 'Check tests', turn: { runId: 'r1', state: 'settled' } },
          { id: 'a1', role: 'assistant', text: 'Spawned worker.' },
        ],
      },
    }),
  });
  await world.openChat('native-wait');
  await fireEvent.press(screen.getByRole('button', { name: 'Session actions' }));
  await presentSheets();
  await settle(world.scheduler);

  expect(screen.getByRole('button', { name: 'Fork chat' })).toBeDisabled();
});
