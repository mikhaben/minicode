import 'expo';
import '../app/runtime';
import { Linking } from 'react-native';
import { fireEvent, screen, within } from '@testing-library/react-native';
import { DEFAULT_APPEARANCE, deriveTheme } from '@minicode/theme';
import { disposeMachineData } from '../data/sourceData';
import { launchChat } from '../testing/chatWorld';
import { crafted } from './chat.fixture';

beforeEach(() => jest.useFakeTimers());
afterEach(() => {
  disposeMachineData();
  jest.runOnlyPendingTimers();
  jest.useRealTimers();
});

test('bare reply links keep their targets behind compact labels, while authored labels survive', async () => {
  const pull = 'https://github.com/acme/app/pull/3685';
  const issue = 'https://github.com/acme/app/issues/77#issuecomment-42';
  const docs = 'https://www.example.org/docs';
  const value = crafted();
  value.session.blocks = [
    { id: 'ask', role: 'user', text: 'Links?', turn: { runId: 'r1', state: 'settled' } },
    { id: 'reply', role: 'assistant', text: `Draft PR is open: ${pull}, see <${issue}> and [review](${pull}). Docs: ${docs}.` },
  ];
  const open = jest.spyOn(Linking, 'openURL').mockResolvedValue(true);
  try {
    const world = await launchChat({ crafted: () => value });
    await world.openChat('crafted');
    expect(screen.getAllByTestId('website-mark-github', { includeHiddenElements: true })).toHaveLength(3);
    for (const label of ['PR #3685', 'Issue #77', 'review', 'example.org/docs']) await fireEvent.press(screen.getByText(label));
    expect(open.mock.calls).toEqual([[pull], [issue], [pull], [docs]]);
    expect(world.called('links.preview')).toEqual([]);
  } finally { open.mockRestore(); }
});

test('the chat feed opens sent and reply links with the X mark and a globe fallback', async () => {
  const sent = 'https://x.com/synthetic', reply = 'https://twitter.com/synthetic', fallback = 'https://example.invalid/path';
  const value = crafted();
  value.session.blocks = [
    { id: 'user-links', role: 'user', text: `See ${sent}.`, turn: { runId: 'r1', state: 'settled' } },
    { id: 'reply-links', role: 'assistant', text: `[Thread on X](${reply}) and [Unknown site](${fallback}).` },
  ];
  const open = jest.spyOn(Linking, 'openURL').mockResolvedValue(true);
  try {
    const world = await launchChat({ crafted: () => value });
    await world.openChat('crafted');
    expect(screen.getAllByTestId('website-mark-x', { includeHiddenElements: true })).toHaveLength(2);
    expect(screen.getByTestId('website-mark-globe', { includeHiddenElements: true })).toBeOnTheScreen();
    const sentLink = within(screen.getByTestId('turn:user:user-links')).getByRole('link');
    const color = deriveTheme(DEFAULT_APPEARANCE).link;
    expect(sentLink).toHaveStyle({ color });
    expect(screen.getByRole('link', { name: 'Thread on X' })).toHaveStyle({ color });
    for (const mark of screen.getAllByTestId('website-mark-x', { includeHiddenElements: true })) expect(mark).toHaveStyle({ tintColor: color });
    await fireEvent.press(sentLink);
    await fireEvent.press(screen.getByRole('link', { name: 'Thread on X' }));
    await fireEvent.press(screen.getByRole('link', { name: 'Unknown site' }));
    expect(open.mock.calls).toEqual([[sent], [reply], [fallback]]);
    expect(world.called('links.preview')).toEqual([{ method: 'links.preview', params: { url: sent } }]);
  } finally { open.mockRestore(); }
});
