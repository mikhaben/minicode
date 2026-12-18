import 'expo';
import '../app/runtime';
import { AppState, Linking, ScrollView, StyleSheet } from 'react-native';
import { act, fireEvent, screen, within } from '@testing-library/react-native';
import { fireGestureHandler, getByGestureTestId } from 'react-native-gesture-handler/jest-utils';
import type { TapGesture } from 'react-native-gesture-handler';
import { presentedSheets } from '@minicode/modals/testing';
import type { Block, HostSession } from '@minicode/protocol';
import { disposeMachineData } from '../data/sourceData';
import { loadPrefsSync, updatePrefs } from '../data/prefs';
import { closeSheet } from '../sheets/sheetContext';
import { launchChat } from '../testing/chatWorld';
import { presentSheets, settle } from '../testing/home';
import { EMPTY_MESSAGE, promptCount, promptLabel, promptsOf } from './prompts';

const CWD = '/Users/demo/code/minicode';
function served(id: string, blocks: Block[], extra: Partial<HostSession['session']> = {}): () => HostSession {
  return () => ({
    app: 'minicode', projectId: 'project-minicode', revision: 1, createdAt: 0, updatedAt: 0, status: 'idle',
    session: { id, cwd: CWD, harness: 'claude', model: 'claude:opus-5-5', modelSettings: {}, runtimeMode: 'supervised', title: id, busy: false, blocks, ...extra },
  });
}
const user = (id: string, text: string, extra: Partial<Block> = {}): Block => ({ id, role: 'user', text, turn: { runId: `run-${id}`, state: 'settled' }, startedAt: 1000, durationMs: 1000, ...extra } as Block);
const reply = (id: string, text: string): Block => ({ id, role: 'assistant', text });

const mockedCurrentState = Object.getOwnPropertyDescriptor(AppState, 'currentState')!;
beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); updatePrefs({ undoSend: false }); Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true, writable: true }); });
afterEach(() => { closeSheet(); disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); jest.restoreAllMocks(); Object.defineProperty(AppState, 'currentState', mockedCurrentState); });

test('the history lists, and the bubble counts, only messages the user sent, labelled by their first line, a note card or their files', () => {
  const blocks = [
    user('a', '\n  Fix   the\tsidebar  \nthen tests'), reply('ra', 'Done.'),
    user('b', '', { noteCard: { id: 'n', slug: 'n', title: 'Pairing notes' } }),
    user('c', '', { attachments: [{ name: 'shot.png' }, { name: 'log.txt' }] } as never),
    user('d', ''),
    user('e', 'From another session', { agentMessages: [{ from: 'other', body: 'From another session', kind: 'message' }] } as never),
    user('f', 'Agent typed', { actor: { kind: 'agent', sessionId: 'other' } } as never),
    user('g', 'Drafted for you', { draft: true } as never),
    user('h', '', { wake: { reason: 'background', summary: 'done' } } as never),
  ] as Block[];
  expect(promptsOf(blocks)).toEqual([
    { id: 'user:a', label: 'Fix the sidebar' }, { id: 'user:b', label: 'Pairing notes' }, { id: 'user:c', label: 'shot.png +1' }, { id: 'user:d', label: EMPTY_MESSAGE },
  ]);
  expect(promptLabel({ text: '', attachments: [{ name: 'one.png' }] } as never)).toBe('one.png');
  expect(promptCount(blocks)).toBe(4);
});

test('a standard user bubble is at most 85% of the feed and a long one 97%, and its text is a native text view for range selection', async () => {
  const long = 'word '.repeat(70).trim();
  const world = await launchChat({ widths: served('widths', [user('short', 'Short ask'), reply('r1', 'Ok.'), user('long', long), reply('r2', 'Ok.')]) });
  await world.openChat('widths');
  const column = (id: string) => StyleSheet.flatten(within(screen.getByTestId(`turn:user:${id}`)).getByTestId('user-turn-column').props.style);
  expect(column('short').maxWidth).toBe('85%');
  expect(column('long').maxWidth).toBe('97%');
  expect(screen.getByText('Short ask').props).toMatchObject({ selectable: true, uiTextView: true });
});

test('a user message reads to VoiceOver as static text and offers each link it holds as an action', async () => {
  const openURL = jest.spyOn(Linking, 'openURL').mockResolvedValue(true);
  try {
    const world = await launchChat({ linked: served('linked', [user('ask', 'Read https://example.com/spec first'), reply('r1', 'Ok.')]) });
    await world.openChat('linked');
    const message = screen.getByText(/^Read /);
    expect(message.props).toMatchObject({ accessible: true, accessibilityRole: 'text', accessibilityLabel: 'Read https://example.com/spec first' });
    expect(message.props.accessibilityActions).toEqual([{ name: 'open-link-0', label: 'Open https://example.com/spec' }]);
    await fireEvent(message, 'accessibilityAction', { nativeEvent: { actionName: 'open-link-0' } });
    expect(openURL).toHaveBeenCalledWith('https://example.com/spec');
  } finally { openURL.mockRestore(); }
});

test('the messages bubble counts the user messages, its sheet lists them without row numbers, and a pick closes the sheet and scrolls the feed to that message', async () => {
  const blocks = [user('a', 'First ask'), reply('ra', 'One.'), user('b', 'Second ask'), reply('rb', 'Two.'), user('c', 'Third ask'), reply('rc', 'Three.')];
  const world = await launchChat({ history: served('history', blocks) });
  await world.openChat('history');
  expect(screen.getByTestId('prompt-bubble').props.accessibilityLabel).toBe('Your messages, 3');
  expect(screen.getByTestId('prompt-bubble-count')).toHaveTextContent('3');
  const scrollTo = jest.spyOn(ScrollView.prototype, 'scrollTo').mockImplementation(() => {});
  await act(async () => { fireGestureHandler<TapGesture>(getByGestureTestId('prompt-bubble tap')); });
  await presentSheets(); await settle(world.scheduler);
  for (const label of ['First ask', 'Second ask', 'Third ask']) {
    const row = screen.getByRole('button', { name: label });
    expect(row).toHaveTextContent(label, { exact: true });
  }
  scrollTo.mockClear();
  await fireEvent.press(screen.getByRole('button', { name: 'First ask' }));
  await presentSheets(); await settle(world.scheduler);
  expect(presentedSheets()).toHaveLength(0);
  expect(scrollTo).toHaveBeenLastCalledWith(expect.objectContaining({ animated: true }));
  expect(screen.getByRole('button', { name: 'Jump to latest' })).toBeOnTheScreen();
});

test('a chat with a single message shows no messages bubble, as the desktop needs two prompts to navigate', async () => {
  const world = await launchChat({ single: served('single', [user('a', 'Only ask'), reply('ra', 'One.')]) });
  await world.openChat('single');
  expect(screen.queryByTestId('prompt-bubble')).not.toBeOnTheScreen();
});

test('the role badge floats above the composer on the left as a short frosted pill and takes no height from the band', async () => {
  const world = await launchChat({ badged: () => ({ ...served('badged', [user('a', 'Ask'), reply('ra', 'One.')])(), attributes: { 'module:plugins': { role: 'captain' } } }) });
  await world.openChat('badged');
  expect(screen.getByTestId('composer-badge-role')).toHaveTextContent('captain');
  const float = StyleSheet.flatten(screen.getByTestId('composer-badges').props.style);
  expect(float).toMatchObject({ position: 'absolute', left: 0, bottom: '100%' });
  expect(float.height).toBeLessThan(34);
});

