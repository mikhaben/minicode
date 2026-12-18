import 'expo';
import '../app/runtime';
import { fireEvent, screen } from '@testing-library/react-native';
import { loadPrefsSync } from '../data/prefs';
import { disposeMachineData } from '../data/sourceData';
import { launchChat } from '../testing/chatWorld';
import { presentSheets, settle } from '../testing/home';
import { KINDS_CHAT, kindsSession } from '../testing/transcriptKinds';

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

// D85; owner, 2026-10-14: the chat shows replies only. Defects: a reply kind dropped from the
// chat, a tool, thinking or status line leaking into it, a hidden tool call shown, or the reply's
// menu missing Copy.
test('the chat shows every reply kind and no tool, thinking or status line', async () => {
  const world = await launchChat({ kinds: kindsSession });
  await world.openChat('kinds');
  for (const text of KINDS_CHAT.shown) expect(screen.getByText(text)).toBeOnTheScreen();
  for (const text of KINDS_CHAT.hidden) expect(screen.queryByText(text)).not.toBeOnTheScreen();
  expect(screen.getByLabelText('Completed: Inspect rows')).toBeOnTheScreen();
  expect(screen.getByLabelText('In progress: Polish spacing')).toBeOnTheScreen();
  expect(screen.queryByText('Undecodable')).not.toBeOnTheScreen();
  expect(screen.queryByLabelText('Row layout') ?? screen.queryByText(/^rows\.png: /)).toBeOnTheScreen();
  await fireEvent(screen.getByText('The rows are tighter now.'), 'longPress');
  await presentSheets(); await settle(world.scheduler);
  expect(screen.getByRole('button', { name: 'Copy' })).toBeOnTheScreen();
});
