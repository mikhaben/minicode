import 'expo';
import '../app/runtime';
import { act, fireEvent, screen } from '@testing-library/react-native';
import { navigationRef } from '../app/AppNavigator';
import { ClientCommands } from '../data/commands';
import { disposeMachineData } from '../data/sourceData';
import { loadPrefsSync, updatePrefs } from '../data/prefs';
import { savePrefs } from '../data/savePrefs';
import { launchChat } from '../testing/chatWorld';
import { settle } from '../testing/home';
import { chooseProject, creates, openNew } from '../testing/newSession';

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); updatePrefs({ undoSend: false }); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

test('a first send takes the native edit at the tap and undoes the same draft after worktree setup', async () => {
  updatePrefs({ undoSend: true });
  const world = await launchChat();
  await act(async () => savePrefs(prefs => ({ newSession: { ...prefs.newSession, checkout: 'worktree' } })));
  await openNew(world);
  await chooseProject(world, 'minicode');
  const stop = world.source.onClientRequest('editorPreflight', async () => ({ blockers: [] }));
  const original = world.source.call;
  let release = () => {};
  world.source.call = ((method, params, options) => method !== 'worktrees.create' ? original(method, params, options)
    : new Promise((resolve, reject) => { release = () => { void original(method, params, options).then(resolve, reject); }; })) as typeof original;

  const field = screen.getByLabelText('Message');
  await fireEvent(field, 'focus');
  await fireEvent.changeText(field, 'Tidy the sideb');
  const button = screen.getByRole('button', { name: 'Send' });
  await act(async () => {
    field.props.onChangeText('  Tidy the sidebar\n');
    await fireEvent.press(button);
  });
  expect(screen.getByTestId('first-bubble')).toHaveTextContent('Tidy the sidebar');
  expect(field).toBe(screen.getByLabelText('Message'));
  expect(field).toHaveDisplayValue('');
  expect(creates(world)).toHaveLength(0);
  await act(async () => { release(); });
  await settle(world.scheduler);
  expect(creates(world)).toMatchObject([{ initialMessage: { text: 'Tidy the sidebar', undoMs: 2500 } }]);
  expect(navigationRef.getCurrentRoute()?.name).toBe('Chat');
  expect(screen.getAllByText('Tidy the sidebar')).toHaveLength(1);
  await fireEvent.press(screen.getByRole('button', { name: 'Undo send' }));
  await settle(world.scheduler);
  expect(navigationRef.getCurrentRoute()?.name).toBe('NewSession');
  expect(screen.getByLabelText('Message').props.value).toBe('  Tidy the sidebar\n');
  expect(creates(world)).toHaveLength(1);
  stop();
});

test('a first send skips a draft cleared before the tap even while Send is still rendered', async () => {
  const world = await launchChat();
  await openNew(world);
  const field = screen.getByLabelText('Message');
  await fireEvent.changeText(field, 'Do not send');
  const button = screen.getByRole('button', { name: 'Send' });
  await act(async () => {
    field.props.onChangeText('');
    await fireEvent.press(button);
  });
  await settle(world.scheduler);
  expect(creates(world)).toHaveLength(0);
  expect(screen.getByLabelText('Message')).toHaveDisplayValue('');
});

test('a first send waits for an attachment added before the tap even while Send is still enabled', async () => {
  const world = await launchChat();
  await openNew(world);
  const edits = jest.spyOn(ClientCommands.prototype, 'edit');
  try {
    await fireEvent.changeText(screen.getByLabelText('Message'), 'Read the attached plan');
    const client = edits.mock.contexts.at(-1) as ClientCommands;
    const [key] = edits.mock.calls.at(-1)!;
    const button = screen.getByRole('button', { name: 'Send' });
    await act(async () => {
      client.addUpload(key, { id: 'plan', name: 'plan.md', mimeType: 'text/markdown', size: 12, kind: 'note', state: 'uploading', progress: 0, uri: 'file:///fake/plan.md' }, () => {});
      await fireEvent.press(button);
    });
    await settle(world.scheduler);
    expect(creates(world)).toHaveLength(0);
    expect(screen.getByLabelText('Message')).toHaveDisplayValue('Read the attached plan');
    expect(screen.getByRole('button', { name: 'Send' })).toBeDisabled();
  } finally { edits.mockRestore(); }
});
