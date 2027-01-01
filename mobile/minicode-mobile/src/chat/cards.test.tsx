import 'expo';
import '../app/runtime';
import { AppState, Linking } from 'react-native';
import { fireEvent, screen, within } from '@testing-library/react-native';
import { CONTINUE_PROMPT } from '@minicode/core';
import type { Block, HostSession } from '@minicode/protocol';
import { DEFAULT_APPEARANCE, deriveTheme } from '@minicode/theme';
import { navigationRef } from '../app/AppNavigator';
import { disposeMachineData } from '../data/sourceData';
import { loadPrefsSync, updatePrefs } from '../data/prefs';
import { closeSheet } from '../sheets/sheetContext';
import { launchChat } from '../testing/chatWorld';
import { presentSheets, settle } from '../testing/home';
import { presentedSheets } from '@minicode/modals/testing';
import { DEMO } from '../testing/chat';
import { size } from '../theme/type';

const CWD = '/Users/demo/code/minicode';
/** A session the test serves: `blocks`, settled unless `running`, with `extra` session fields. */
function served(id: string, blocks: Block[], options: { harness?: string; running?: boolean; extra?: Partial<HostSession['session']>; top?: Partial<HostSession> } = {}): () => HostSession {
  return () => ({
    app: 'minicode', projectId: 'project-minicode', revision: 1, createdAt: 0, updatedAt: 0, status: options.running ? 'running' : 'idle', ...(options.running ? { runId: 'run-1' } : {}), ...options.top,
    session: { id, cwd: CWD, harness: options.harness ?? 'claude', model: 'claude:opus-5-5', modelSettings: {}, runtimeMode: 'supervised', title: id, busy: !!options.running, blocks, ...options.extra },
  });
}
const ask = (state: 'settled' | 'running' | 'failed', extra: Partial<Block> = {}): Block => ({ id: 'ask', role: 'user', text: 'Go', turn: { runId: 'run-1', state }, startedAt: 1000, ...extra } as Block);

// React Native's jest setup mocks `currentState` as a function; a staged send needs 'active'.
const mockedCurrentState = Object.getOwnPropertyDescriptor(AppState, 'currentState')!;
beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); updatePrefs({ undoSend: false }); Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true, writable: true }); });
afterEach(() => { closeSheet(); disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); jest.restoreAllMocks(); Object.defineProperty(AppState, 'currentState', mockedCurrentState); });

// M1. Defects: the sign-in notice has no way to sign in, signs in on another machine, or a harness
// the phone can't sign in to here goes nowhere instead of its machine's Accounts.
test("a sign-in notice's Sign in opens the harness's sign-in sheet for the chat's machine", async () => {
  const blocks: Block[] = [ask('settled'), { id: 'auth', role: 'system', text: 'Not logged in', authRequired: true }];
  const world = await launchChat({ signin: served('signin', blocks) });
  await world.openChat('signin');
  expect(screen.getByText('Sign in to Claude Code on Demo')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Sign in' }));
  await presentSheets();
  await settle(world.scheduler);
  expect(world.called('accounts.signin.start').map(call => call.params)).toEqual([expect.objectContaining({ provider: 'claude' })]);
});

test("a Google sign-in notice opens Google's code sheet for the chat's machine, not Claude's", async () => {
  const blocks: Block[] = [ask('settled'), { id: 'auth', role: 'system', text: 'Not logged in', authRequired: true }];
  const world = await launchChat({ signin: served('signin', blocks, { harness: 'antigravity', extra: { model: 'antigravity:gemini-3.5-pro' } }) });
  await world.openChat('signin');
  await fireEvent.press(screen.getByRole('button', { name: 'Sign in' }));
  await presentSheets();
  await settle(world.scheduler);
  expect(world.called('accounts.signin.start').map(call => call.params)).toEqual([expect.objectContaining({ provider: 'antigravity', flow: 'code' })]);
  expect(navigationRef.getCurrentRoute()?.name).not.toBe('Accounts');
});

test("a sign-in notice for a harness without a sign-in sheet opens its machine's Accounts", async () => {
  const blocks: Block[] = [ask('settled'), { id: 'auth', role: 'system', text: 'Not logged in', authRequired: true }];
  const world = await launchChat({ signin: served('signin', blocks, { harness: 'pi', extra: { model: 'pi:default' } }) });
  await world.openChat('signin');
  await fireEvent.press(screen.getByRole('button', { name: 'Sign in' }));
  await settle(world.scheduler);
  expect(navigationRef.getCurrentRoute()).toMatchObject({ name: 'Accounts', params: { machine: DEMO } });
});

// M5, as the desktop: an interrupt is a quiet line, an error the failure card's look even in a turn
// that settled, and an interjection stays hidden. Defects: either notice vanishes, the failed
// turn's error shows twice, or the interjection shows.
test('notices inside a turn show: an interrupt as a quiet line, an error as a red card, an interjection not at all', async () => {
  const blocks: Block[] = [
    ask('settled'),
    { id: 'reply', role: 'assistant', text: 'Partial answer.' },
    { id: 'cut', role: 'system', text: 'The machine restarted and cut this turn short.', notice: 'interrupt' },
    { id: 'err', role: 'system', text: 'Tool server crashed: exit 1', notice: 'error' },
    { id: 'aside', role: 'system', text: 'Harness aside', interjection: { customType: 'advisor', severity: 'nit' } },
    { id: 'ask-2', role: 'user', text: 'Again', turn: { runId: 'run-2', state: 'failed', error: 'The turn failed hard' }, startedAt: 5000 },
    { id: 'err-2', role: 'system', text: 'Exit code 2', notice: 'error' },
  ];
  const world = await launchChat({ notices: served('notices', blocks) });
  await world.openChat('notices');
  expect(screen.getByTestId('notice-interrupt')).toHaveTextContent('The machine restarted and cut this turn short.');
  const error = screen.getByLabelText('Error');
  expect(within(error).getByText('Tool server crashed: exit 1')).toBeOnTheScreen();
  expect(screen.queryByText('Harness aside')).toBeNull();
  expect(within(screen.getByLabelText('Turn failed')).getByText('Exit code 2')).toBeOnTheScreen();
  expect(screen.getAllByText('Exit code 2')).toHaveLength(1);
});

// M6. Defect: during a provider's retries the running turn's line says only what it did last.
test("the running turn's line adds the provider's retry", async () => {
  const blocks: Block[] = [ask('running'), { id: 'reply', role: 'assistant', text: 'Looking.' }];
  const world = await launchChat({ retry: served('retry', blocks, { running: true, extra: { providerRetry: 'Overloaded, retrying in 8s (2/10)' } }) });
  await world.openChat('retry');
  expect(within(screen.getByTestId('work-row')).getByText('Overloaded, retrying in 8s (2/10)')).toBeOnTheScreen();
});

// M7, the desktop's card. Defects: after the reset there is nothing to press, Resume sends other
// words than the desktop's, the card can't be dismissed, the switch keeps its old words, Dismiss
// falls out of the card's button row as a loose text action, or the daemon's account-switch reason is
// dropped, reworded or shown when there is none.
test('a usage limit that has reset offers Resume with the continue prompt and Dismiss', async () => {
  const blocks: Block[] = [ask('settled'), { id: 'reply', role: 'assistant', text: 'Stopped here.' }];
  const world = await launchChat({ limit: served('limit', blocks, { extra: { usageLimit: { resetsAt: Date.now() - 60_000, resumeAtReset: false } } }) });
  await world.openChat('limit');
  const card = screen.getByLabelText('Usage limit');
  expect(within(card).queryByRole('switch')).toBeNull();
  expect(within(card).queryByText(/switch account/)).toBeNull();
  const actions = within(card).getByTestId('usage-limit-actions');
  expect(within(actions).getAllByRole('button').map(button => button.props.accessibilityLabel)).toEqual(['Dismiss', 'Resume']);
  expect(within(actions).getByRole('button', { name: 'Dismiss' })).toHaveStyle({ minHeight: size.button });
  expect(within(card).getByRole('button', { name: 'Resume' })).toBeEnabled();
  await fireEvent.press(within(card).getByRole('button', { name: 'Resume' }));
  await settle(world.scheduler);
  expect(world.called('sessions.send').map(call => (call.params as { text: string }).text)).toEqual([CONTINUE_PROMPT]);
  await fireEvent.press(within(screen.getByLabelText('Usage limit')).getByRole('button', { name: 'Dismiss' }));
  await settle(world.scheduler);
  expect(world.called('sessions.usageLimit.update').map(call => call.params)).toEqual([{ sessionId: 'limit', dismiss: true }]);
});

test('Resume sends its continue prompt at once even with Undo send on', async () => {
  updatePrefs({ undoSend: true });
  const blocks: Block[] = [ask('settled'), { id: 'reply', role: 'assistant', text: 'Stopped here.' }];
  const world = await launchChat({ limit: served('limit', blocks, { extra: { usageLimit: { resetsAt: Date.now() - 60_000, resumeAtReset: false } } }) });
  await world.openChat('limit');
  await fireEvent.press(within(screen.getByLabelText('Usage limit')).getByRole('button', { name: 'Resume' }));
  await settle(world.scheduler);
  const [sent] = world.called('sessions.send');
  expect(sent?.params).toMatchObject({ text: CONTINUE_PROMPT });
  expect(sent?.params).not.toHaveProperty('undoMs');
});

test('before the reset the switch reads Resume at reset, and Resuming at reset once on', async () => {
  const blocks: Block[] = [ask('settled'), { id: 'reply', role: 'assistant', text: 'Stopped here.' }];
  const world = await launchChat({ limit: served('limit', blocks, { extra: { usageLimit: { resetsAt: Date.now() + 3_600_000, resumeAtReset: true, rotationError: "Couldn't switch account: Developer is in use by Pi" } } }) });
  await world.openChat('limit');
  const card = screen.getByLabelText('Usage limit');
  expect(within(card).getByText("Couldn't switch account: Developer is in use by Pi")).toBeOnTheScreen();
  expect(within(card).getByRole('switch', { name: 'Resuming at reset' })).toBeChecked();
  expect(within(card).queryByRole('button', { name: 'Resume' })).toBeNull();
  const actions = within(card).getByTestId('usage-limit-actions');
  expect(within(actions).queryByRole('switch')).toBeNull();
  expect(within(actions).getAllByRole('button').map(button => button.props.accessibilityLabel)).toEqual(['Dismiss']);
  expect(within(actions).getByRole('button', { name: 'Dismiss' })).toHaveStyle({ minHeight: size.button });
  await fireEvent.press(within(card).getByRole('switch'));
  await settle(world.scheduler);
  expect(world.called('sessions.usageLimit.update').map(call => call.params)).toEqual([{ sessionId: 'limit', resumeAtReset: false }]);
});

test('a limit the account blocked offers its provider action instead of Resume or Resume at reset', async () => {
  const open = jest.spyOn(Linking, 'openURL').mockResolvedValue(true);
  const blocks: Block[] = [ask('settled'), { id: 'reply', role: 'assistant', text: 'Stopped here.' }];
  const world = await launchChat({ limit: served('limit', blocks, { harness: 'codex', extra: { model: 'codex:gpt-5', usageLimit: { resetsAt: Date.now() + 3_600_000, resumeAtReset: false, accountBlock: 'creditsExhausted' } } }) });
  await world.openChat('limit');
  const card = screen.getByLabelText('Usage limit');
  expect(within(card).getByText('Account blocked')).toBeOnTheScreen();
  expect(within(card).queryByText('Paused')).toBeNull();
  expect(within(card).getByText("The account refused this turn. It won't continue by itself.")).toBeOnTheScreen();
  expect(within(card).queryByRole('switch')).toBeNull();
  const actions = within(card).getByTestId('usage-limit-actions');
  expect(within(actions).getAllByRole('button').map(button => button.props.accessibilityLabel)).toEqual(['Dismiss', 'Add credits']);
  await fireEvent.press(within(actions).getByRole('button', { name: 'Add credits' }));
  expect(open).toHaveBeenCalledWith('https://chatgpt.com/settings/usage');
  open.mockRestore();
});

// M8, the desktop's title (core `composeToolTitle` with the session's folder). Defects: every
// approval reads "Run a command", an edit shows its raw input as a command, or a shell command
// loses its full text.
test("an approval is titled by its tool, and only a shell command shows its command", async () => {
  const edit: Block[] = [ask('running'), { id: 'tool', role: 'tool', kind: 'edit', title: 'Edit', detail: '{"file_path":"x"}', status: 'pending', approval: { requestId: 'req-1' },
    preview: { kind: 'write', path: `${CWD}/src/auth/refresh.ts` } }];
  const world = await launchChat({ edit: served('edit', edit, { running: true }) });
  await world.openChat('edit');
  const card = screen.getByLabelText('Approval');
  expect(within(card).getByText('Edit src/auth/refresh.ts')).toBeOnTheScreen();
  expect(within(card).queryByText('Run a command')).toBeNull();
  expect(within(card).queryByText('{"file_path":"x"}')).toBeNull();
});

test('a shell approval keeps its full command under its title', async () => {
  const shell: Block[] = [ask('running'), { id: 'tool', role: 'tool', kind: 'execute', title: 'pnpm test', detail: 'pnpm test --filter @minicode/mobile', status: 'pending', approval: { requestId: 'req-1' } }];
  const world = await launchChat({ shell: served('shell', shell, { running: true }) });
  await world.openChat('shell');
  const card = screen.getByLabelText('Approval');
  expect(within(card).getByText('pnpm test')).toBeOnTheScreen();
  expect(within(card).getByText('pnpm test --filter @minicode/mobile')).toBeOnTheScreen();
});

test("a URL in the user's own bubble opens on a tap, a file name stays plain, and a long press neither opens it nor a menu", async () => {
  const open = jest.spyOn(Linking, 'openURL').mockResolvedValue(true);
  const blocks: Block[] = [{ id: 'ask', role: 'user', text: 'See https://example.invalid/build/7 and notes.md', turn: { runId: 'run-1', state: 'settled' }, startedAt: 1000 },
    { id: 'reply', role: 'assistant', text: 'Seen.' }];
  const world = await launchChat({ link: served('link', blocks) });
  await world.openChat('link');
  const link = screen.getByRole('link', { name: 'https://example.invalid/build/7' });
  await fireEvent.press(link);
  expect(open).toHaveBeenCalledWith('https://example.invalid/build/7');
  expect(screen.getAllByRole('link')).toHaveLength(1);
  await fireEvent(link, 'longPress');
  await presentSheets();
  expect(presentedSheets()).toHaveLength(0);
  expect(open).toHaveBeenCalledTimes(1);
});

test('a start timeout offers Retry without diagnosing folder access', async () => {
  const blocks: Block[] = [ask('failed', { turn: { runId: 'run-1', state: 'failed', error: 'Claude Code did not start' } } as Partial<Block>),
    { id: 'err', role: 'system', text: 'No answer within 60 s.', notice: 'error', startTimedOut: true }];
  const world = await launchChat({ timeout: served('timeout', blocks) });
  await world.openChat('timeout');
  const card = screen.getByLabelText('Turn failed');
  expect(within(card).getByText('Claude Code didn’t start')).toBeOnTheScreen();
  expect(within(card).getByText('No answer within 60 s.')).toBeOnTheScreen();
  expect(within(card).getByRole('button', { name: 'Retry' })).toBeEnabled();
  expect(within(card).queryByText(/folder access/i)).toBeNull();
});

test('a failed card suppresses duplicate trimmed detail text', async () => {
  const reason = 'The selected account changed before continuation.';
  const blocks: Block[] = [ask('failed', { turn: { runId: 'run-1', state: 'failed', error: reason } } as Partial<Block>),
    { id: 'err', role: 'system', text: `  ${reason}\n`, notice: 'error' }];
  const world = await launchChat({ dup: served('dup', blocks) });
  await world.openChat('dup');
  const card = screen.getByLabelText('Turn failed');
  expect(within(card).getAllByText(reason)).toHaveLength(1);
});

test.each([['automatic', 0], ['user', 1]] as const)('a failed %s compaction leaves its line and %i failure cards', async (origin, cards) => {
  const error = 'Error running remote compact task: workspace routing discovery timed out';
  const blocks: Block[] = [ask('failed', { text: '/compact', compaction: { origin }, durationMs: 3000, turn: { runId: 'run-1', state: 'failed', error } } as Partial<Block>),
    { id: 'err', role: 'system', text: error, notice: 'error' }];
  const world = await launchChat({ compacted: served('compacted', blocks) });
  await world.openChat('compacted');
  const red = { color: deriveTheme(DEFAULT_APPEARANCE).failed };
  const line = within(screen.getByTestId('compaction')).getByText('Compaction failed');
  if (origin === 'automatic') expect(line).toHaveStyle(red);
  else expect(line).not.toHaveStyle(red);
  expect(screen.queryAllByLabelText('Turn failed')).toHaveLength(cards);
  expect(screen.queryAllByText(error)).toHaveLength(cards);
  expect(screen.queryAllByRole('button', { name: 'Retry' })).toHaveLength(cards);
});
