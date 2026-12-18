import 'expo';
import '../app/runtime';
import { AppState } from 'react-native';
import { act, fireEvent, screen, within } from '@testing-library/react-native';
import { HostError } from '@minicode/host';
import { nativeClient } from '../data/clientRuntime';
import { disposeMachineData } from '../data/sourceData';
import { loadPrefsSync, updatePrefs } from '../data/prefs';
import { presentSheets, settle } from '../testing/home';
import { swipeBack } from '../testing/navigation';
import { serveDemo } from '../testing/machines';
import { launch, openCrafted, openRow, runOf } from './chat.fixture';

const mockedCurrentState = Object.getOwnPropertyDescriptor(AppState, 'currentState')!;
beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); updatePrefs({ undoSend: false }); Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true, writable: true }); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); Object.defineProperty(AppState, 'currentState', mockedCurrentState); });

test('Edit and resend shows only under the last message D19 lets you edit, never on Claude, and resends with sessions.editLastTurn', async () => {
  const world = await launch();
  await openCrafted(world);
  expect(screen.queryByRole('button', { name: 'Edit and resend' })).not.toBeOnTheScreen();
  await swipeBack(); await settle(world.scheduler);
  const { sessionId } = await world.source.call('sessions.create', { projectId: 'project-minicode', harness: 'pi', model: 'pi:default', runtimeMode: 'supervised' });
  await world.source.call('sessions.send', { sessionId, text: 'Draft the notes' });
  await settle(world.scheduler, 360);
  await world.source.call('sessions.approve', { sessionId, runId: await runOf(world.source, 'project-minicode', sessionId), requestId: `${await runOf(world.source, 'project-minicode', sessionId)}/approval`, decision: 'allow' });
  await settle(world.scheduler, 600);
  await openRow(world, 'Draft the notes');
  const bubble = screen.getAllByTestId(/^turn:user:/).at(-1)!;
  expect(screen.getAllByRole('button', { name: 'Edit and resend' })).toHaveLength(1);
  await fireEvent.press(within(bubble).getByRole('button', { name: 'Edit and resend' }));
  await presentSheets();
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('Draft the notes');
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Draft the release notes');
  const checking = jest.spyOn(nativeClient.queuedSends!, 'holds').mockReturnValue(true);
  try {
    await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
    await settle(world.scheduler);
    expect(world.called('sessions.editLastTurn')).toHaveLength(0);
    expect(screen.getByLabelText('Message')).toHaveDisplayValue('Draft the release notes');
  } finally { checking.mockRestore(); }
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(world.scheduler);
  expect(world.called('sessions.editLastTurn').map(call => call.params)).toEqual([{ sessionId, text: 'Draft the release notes' }]);
  expect(world.called('sessions.send')).toHaveLength(0);
});

// D19: edit mode ends when the edit is accepted, also through Retry. Defect: after a lost receipt
// and Retry, the next message goes out as another `sessions.editLastTurn` and replaces the
// exchange the edit just completed.
test('an edit accepted through Retry ends edit mode, so the next message is a plain send', async () => {
  const world = await launch();
  const { sessionId } = await world.source.call('sessions.create', { projectId: 'project-minicode', harness: 'pi', model: 'pi:default', runtimeMode: 'supervised' });
  const settleTurn = async () => {
    await settle(world.scheduler, 360);
    const runId = await runOf(world.source, 'project-minicode', sessionId);
    await act(async () => { await world.source.call('sessions.approve', { sessionId, runId, requestId: `${runId}/approval`, decision: 'allow' }); });
    await settle(world.scheduler, 600);
  };
  await world.source.call('sessions.send', { sessionId, text: 'Draft the notes' });
  await settleTurn();
  let lose = true;
  const original = world.host.call;
  world.host.call = (async (method, params, options) => {
    const result = await original(method, params, options);
    if (method === 'sessions.editLastTurn' && lose) { lose = false; throw new HostError('Lost edit receipt', { uncertain: true }); }
    return result;
  }) as typeof original;
  await act(async () => { serveDemo(world.host); });
  await openRow(world, 'Draft the notes');
  await fireEvent(within(screen.getAllByTestId(/^turn:user:/).at(-1)!).getByText('Draft the notes'), 'longPress');
  await presentSheets(); await settle(world.scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Edit and resend' }));
  await presentSheets();
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Draft the release notes');
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(world.scheduler);
  expect(screen.getByText(/Edit delivery not confirmed/)).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Retry original command' }));
  await settleTurn();
  expect(screen.queryByText(/Edit delivery not confirmed/)).not.toBeOnTheScreen();
  await fireEvent.changeText(screen.getByLabelText('Message'), 'Now summarise them');
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(world.scheduler);
  expect(world.called('sessions.editLastTurn').map(call => call.params)).toEqual([{ sessionId, text: 'Draft the release notes' }, { sessionId, text: 'Draft the release notes' }]);
  expect(world.called('sessions.send').map(call => call.params)).toEqual([{ sessionId, text: 'Now summarise them', followUp: 'steer' }]);
});

// Parity audit H2 (parent, 2026-10-23), the desktop's `lastTurnRecall`. Defect: Edit and resend
// drops the message's files, so the edit replaces the exchange without them.
test("Edit and resend keeps the message's files", async () => {
  const text = 'Compare these';
  const world = await launch();
  const { sessionId } = await world.source.call('sessions.create', { projectId: 'project-minicode', harness: 'pi', model: 'pi:default', runtimeMode: 'supervised' });
  const files = [
    { blobId: '33333333-3333-4333-8333-333333333333', name: 'shot.png', mimeType: 'image/png', size: 4, kind: 'image' as const },
    { blobId: '44444444-4444-4444-8444-444444444444', name: 'plan.md', mimeType: 'text/markdown', size: 4, kind: 'file' as const },
  ];
  for (const file of files) await world.source.call('blobs.upload', { id: file.blobId, name: file.name, mimeType: file.mimeType, size: file.size, offset: 0, data: 'AAAAAA==' });
  await world.source.call('sessions.send', { sessionId, text, attachments: files });
  await settle(world.scheduler, 360);
  let runId = '';
  const read = world.source.subscribe('session', { sessionId }, { snapshot(sync) { if (sync.kind === 'snapshot') runId = sync.value.runId ?? ''; }, event() {} });
  await settle(world.scheduler);
  read.close();
  await world.source.call('sessions.approve', { sessionId, runId, requestId: `${runId}/approval`, decision: 'allow' });
  await settle(world.scheduler, 600);
  await world.openChat(sessionId);
  await fireEvent(within(screen.getAllByTestId(/^turn:user:/).at(-1)!).getByText(text), 'longPress');
  await presentSheets(); await settle(world.scheduler);
  await fireEvent.press(screen.getByRole('button', { name: 'Edit and resend' }));
  await presentSheets();
  expect(screen.getByLabelText('Message')).toHaveDisplayValue(text);
  const composer = screen.getByTestId('composer-band');
  expect(within(composer).getByLabelText('shot.png')).toBeOnTheScreen();
  expect(within(composer).getByLabelText('plan.md')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Send' }));
  await settle(world.scheduler);
  expect(world.called('sessions.editLastTurn').map(call => call.params)).toEqual([{ sessionId, text, attachments: files }]);
  expect(world.called('sessions.send')).toHaveLength(0);
});
