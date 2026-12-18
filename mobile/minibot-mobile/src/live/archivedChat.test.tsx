import { act, fireEvent, within } from '@testing-library/react-native';
import { archiveWithMessage, fixture, navigationSettled, openSide, settings, sheetOpened, topConversation } from './journeys.fixture';
import { liveNavigation } from './tapRouting';

type Fixture = Awaited<ReturnType<typeof fixture>>;

async function openArchived(f: Fixture) {
  await archiveWithMessage(f, f.side.sessionId);
  await settings(f, 'Chats');
  const calls = jest.spyOn(f.host, 'call');
  await fireEvent.press(f.view.getByRole('button', { name: /^Real conversation(, |$)/ })); await f.flush(); await navigationSettled(); await f.flush();
  return calls;
}
const writes = (calls: jest.SpyInstance) => calls.mock.calls.filter(([method]) => method === 'sessions.update' || method === 'sessions.delete');

beforeEach(() => { jest.useFakeTimers(); jest.clearAllMocks(); });
afterEach(() => { jest.useRealTimers(); jest.restoreAllMocks(); });

test('a tap on an archived chat in Settings > Chats opens its transcript read-only with the Archived bar in place of the composer (defects: the tap does nothing or changes the chat, the chat bounces back to Archives, or it offers a composer)', async () => {
  const f = await fixture();
  const calls = await openArchived(f);
  expect(liveNavigation.getCurrentRoute()?.name).toBe('Conversation');
  const chat = topConversation(f.view);
  expect(chat.getByText('Real request')).toBeOnTheScreen();
  const bar = within(chat.getByTestId('archived-bar'));
  expect(bar.getByText('Archived')).toBeOnTheScreen();
  expect(bar.getByRole('button', { name: 'Unarchive' })).toBeEnabled();
  expect(bar.getByRole('button', { name: 'Delete' })).toBeEnabled();
  expect(chat.queryByTestId('live-composer')).toBeNull();
  expect(writes(calls)).toEqual([]);
  await f.view.unmount();
});

test('Unarchive in an opened archived chat sends one unarchive and the chat takes messages again (defects: a command other than the row\'s restore, or the chat stays read-only)', async () => {
  const f = await fixture();
  const calls = await openArchived(f);
  await fireEvent.press(within(topConversation(f.view).getByTestId('archived-bar')).getByRole('button', { name: 'Unarchive' })); await f.flush(); await f.flush();
  expect(writes(calls)).toEqual([['sessions.update', { sessionId: f.side.sessionId, projectId: f.project.id, archived: false }, expect.objectContaining({ env: 'a' })]]);
  expect(liveNavigation.getCurrentRoute()?.name).toBe('Conversation');
  expect(topConversation(f.view).queryByTestId('archived-bar')).toBeNull();
  expect(topConversation(f.view).getByTestId('live-composer')).toBeOnTheScreen();
  expect((await f.host.call('sessions.archive', { offset: 0, limit: 25 })).sessions.map(row => row.id)).not.toContain(f.side.sessionId);
  await f.view.unmount();
});

test('Delete in an opened archived chat asks the archive row\'s confirmation, then deletes it and returns to Chats (defects: no confirmation, Cancel still deletes, or the deleted chat stays open)', async () => {
  const f = await fixture();
  const calls = await openArchived(f);
  const remove = () => within(topConversation(f.view).getByTestId('archived-bar')).getByRole('button', { name: 'Delete' });
  await fireEvent.press(remove()); await sheetOpened();
  expect(f.view.getByText('Delete archived conversation?')).toBeOnTheScreen();
  expect(f.view.getByText('History and attached descendants are deleted. This cannot be undone.')).toBeOnTheScreen();
  await fireEvent.press(f.view.getByRole('button', { name: 'Cancel' })); await sheetOpened(); await f.flush();
  expect(writes(calls)).toEqual([]);
  await fireEvent.press(remove()); await sheetOpened();
  await fireEvent.press(f.view.getAllByRole('button', { name: 'Delete' }).at(-1)!); await sheetOpened(); await f.flush(); await navigationSettled(); await f.flush();
  expect(writes(calls)).toEqual([['sessions.delete', { sessionId: f.side.sessionId, projectId: f.project.id }, expect.objectContaining({ env: 'a' })]]);
  expect(liveNavigation.getCurrentRoute()?.name).toBe('SettingsPage');
  expect(f.view.queryByTestId('archived-bar')).toBeNull();
  await f.view.unmount();
});

test('a chat on screen that another device archives still leaves for Archives (defect: opening archived chats read-only also kept this one on screen)', async () => {
  const f = await fixture();
  await openSide(f, 'Real conversation');
  expect(liveNavigation.getCurrentRoute()?.name).toBe('Conversation');
  await act(async () => { await f.host.call('sessions.update', { sessionId: f.side.sessionId, projectId: f.project.id, archived: true }); }); await f.flush(); await navigationSettled();
  expect(liveNavigation.getCurrentRoute()?.name).toBe('Archives');
  await f.view.unmount();
});

test('the open delete confirmation refuses a chat restored by another device', async () => {
  const f = await fixture();
  const calls = await openArchived(f);
  await fireEvent.press(within(topConversation(f.view).getByTestId('archived-bar')).getByRole('button', { name: 'Delete' }));
  await sheetOpened();
  expect(f.view.getByText('Delete archived conversation?')).toBeOnTheScreen();
  await act(async () => { await f.host.call('sessions.update', { sessionId: f.side.sessionId, projectId: f.project.id, archived: false }); });
  await f.flush();
  expect(topConversation(f.view).queryByTestId('archived-bar')).toBeNull();
  await fireEvent.press(f.view.getByRole('button', { name: 'Delete' }));
  await sheetOpened(); await f.flush();
  expect(writes(calls).filter(([method]) => method === 'sessions.delete')).toEqual([]);
  expect(liveNavigation.getCurrentRoute()?.name).toBe('Conversation');
  expect(f.view.getByText('The archived conversation changed. Nothing was deleted.')).toBeOnTheScreen();
  await f.view.unmount();
});
