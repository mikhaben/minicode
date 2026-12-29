import 'expo';
import '../app/runtime';
import { fireEvent, screen, within } from '@testing-library/react-native';
import type { AgentMessage, HostSession } from '@minicode/protocol';
import { disposeMachineData } from '../data/sourceData';
import { loadPrefsSync } from '../data/prefs';
import { launchChat } from '../testing/chatWorld';
import { settle } from '../testing/home';
import { crafted } from './chat.fixture';

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

function report(index: number, to = 'parent'): AgentMessage {
  return {
    version: 1,
    kind: 'outcome',
    status: 'settled',
    from: `worker-${index}`,
    to,
    body: `Report body ${index}`,
    deliveryId: `delivery-report-${index}`,
  };
}

function finding(index: number, to = 'parent'): AgentMessage {
  return {
    version: 1,
    kind: 'notice',
    coordination: 'finding',
    from: `worker-${index}`,
    to,
    body: `Finding body ${index}`,
    deliveryId: `delivery-finding-${index}`,
  };
}

function pausedSession(id: string, queuedMessages: NonNullable<HostSession['session']['queuedMessages']>, uncertainQueueIds: string[] = []): HostSession {
  const base = crafted();
  return {
    ...base,
    status: 'idle',
    runId: null,
    session: {
      ...base.session,
      id,
      busy: false,
      queueStatus: 'paused',
      blocks: [{ id: 'ask', role: 'user', text: 'Run checks', startedAt: 1000, turn: { runId: 'first', state: 'stopped' } }],
      queuedMessages,
      uncertainQueueIds,
    },
  };
}

test('a single paused agent report keeps the Discard label and removes its queue entry', async () => {
  const world = await launchChat({
    single: () => pausedSession('single', [{ id: 'q-one', text: 'raw', followUp: 'queue', agentMessages: [report(1, 'single')], attachments: [] }]),
  });
  await world.openChat('single');
  const feed = within(screen.getByTestId('transcript'));
  const button = feed.getByRole('button', { name: 'Discard' });
  expect(button).toBeOnTheScreen();
  expect(feed.queryByRole('button', { name: /^Discard all / })).not.toBeOnTheScreen();
  await fireEvent.press(button);
  await settle(world.scheduler);
  expect(world.called('sessions.queue.remove').map(call => call.params)).toEqual([{ sessionId: 'single', queueId: 'q-one' }]);
});

test('a grouped paused report entry shows Discard all N with accessible count', async () => {
  const world = await launchChat({
    grouped: () => pausedSession('grouped', [{
      id: 'q-three',
      text: 'raw',
      followUp: 'queue',
      agentMessages: [report(1, 'grouped'), report(2, 'grouped'), report(3, 'grouped')],
      attachments: [],
    }]),
  });
  await world.openChat('grouped');
  const feed = within(screen.getByTestId('transcript'));
  const button = feed.getByRole('button', { name: 'Discard all 3' });
  expect(button).toBeOnTheScreen();
  expect(feed.queryByRole('button', { name: 'Discard' })).not.toBeOnTheScreen();
  await fireEvent.press(button);
  await settle(world.scheduler);
  expect(world.called('sessions.queue.remove').map(call => call.params)).toEqual([{ sessionId: 'grouped', queueId: 'q-three' }]);
});

test('a grouped paused packet entry threads count through AgentQueueControl to Discard all N', async () => {
  const world = await launchChat({
    packets: () => pausedSession('packets', [{
      id: 'q-packets',
      text: 'raw',
      followUp: 'queue',
      agentMessages: [finding(1, 'packets'), finding(2, 'packets'), finding(3, 'packets'), finding(4, 'packets')],
      attachments: [],
    }]),
  });
  await world.openChat('packets');
  const feed = within(screen.getByTestId('transcript'));
  const button = feed.getByRole('button', { name: 'Discard all 4' });
  expect(button).toBeOnTheScreen();
  expect(feed.queryByRole('button', { name: 'Discard' })).not.toBeOnTheScreen();
  await fireEvent.press(button);
  await settle(world.scheduler);
  expect(world.called('sessions.queue.remove').map(call => call.params)).toEqual([{ sessionId: 'packets', queueId: 'q-packets' }]);
});

test('a large uncertain grouped report entry names its full count in Discard all N', async () => {
  const reports = Array.from({ length: 250 }, (_, index) => report(index, 'large'));
  const world = await launchChat({
    large: () => pausedSession('large', [{
      id: 'q-large',
      text: 'raw',
      followUp: 'queue',
      agentMessages: reports,
      attachments: [],
    }], ['q-large']),
  });
  await world.openChat('large');
  const feed = within(screen.getByTestId('transcript'));
  expect(feed.getByRole('button', { name: 'Discard all 250' })).toBeOnTheScreen();
});
