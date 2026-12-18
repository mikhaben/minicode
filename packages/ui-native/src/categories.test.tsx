import { fireEvent, render } from '@testing-library/react-native';
import { Linking, Text } from 'react-native';
import { AccountStatus, PairingForm, RequestActions } from './index';
const tokens = { foreground: '#eee', background: '#111', accent: '#7af', error: '#f88' };
const renderAction = (action: { label: string; onPress(): void }) => <Text accessibilityRole="button" onPress={action.onPress}>{action.label}</Text>;
const shape = { radius: 7, disabledOpacity: 0.3, pressedOpacity: 0.6, answerKey: 'chat' };
test('pending or resolved approval cannot submit another decision', async () => {
  const approve = jest.fn(), request = { kind: 'approval' as const, requestId: 'real-request', title: 'Run tool' };
  const view = await render(<RequestActions {...shape} request={request} pending onApprove={approve} onAnswer={jest.fn()} />);
  await fireEvent.press(view.getByLabelText('Allow')); expect(approve).not.toHaveBeenCalled();
  await view.rerender(<RequestActions {...shape} request={{ ...request, decided: 'allow' }} pending={false} onApprove={approve} onAnswer={jest.fn()} />);
  expect(view.queryByRole('button')).toBeNull(); expect(view.getByText('Allowed')).toBeTruthy();
});
test('uncertain account, no usage and a failed old read do not turn into a healthy zero', async () => {
  const view = await render(<AccountStatus account={{ status: 'uncertain' }} usage={{ kind: 'reading' }} tokens={tokens} renderAction={renderAction} clock="24h" provider="claude" />);
  expect(view.getByText('Refresh unconfirmed')).toBeTruthy(); expect(view.getByText('Reading usage…')).toBeTruthy(); expect(view.queryByText('0%')).toBeNull();
  await view.rerender(<AccountStatus account={{ status: 'unknown' }} usage={{ kind: 'reading' }} tokens={tokens} renderAction={renderAction} clock="24h" provider="claude" />);
  expect(view.getByText('Account status unknown')).toBeTruthy();
  await view.rerender(<AccountStatus account={{ status: 'reconnect' }} usage={{ kind: 'unavailable', message: 'No subscription' }} tokens={tokens} renderAction={renderAction} clock="24h" provider="claude" />);
  expect(view.getByText('Sign in again')).toBeTruthy(); expect(view.getByText('No subscription')).toBeTruthy();
  await view.rerender(<AccountStatus account={{ status: 'ok' }} usage={{ kind: 'windows', windows: [{ kind: 'session', label: 'Session', usedPercent: 42, windowMinutes: 300 }], failedRead: { error: 'Expired access', readAt: null, retryAt: null } }} tokens={tokens} renderAction={renderAction} clock="24h" provider="claude" />);
  expect(view.getByText(/Expired access/)).toBeTruthy();
});
test('a paused subscription and a long-failed read never show bars that look live', async () => {
  const open = jest.spyOn(Linking, 'openURL').mockResolvedValue(true);
  const now = Date.parse('2026-11-21T18:00:00Z'), hour = 3_600_000;
  const shown = (usage: Parameters<typeof AccountStatus>[0]['usage'], provider = 'claude') => <AccountStatus account={{ status: 'ok' }} usage={usage} tokens={tokens} renderAction={renderAction} clock="24h" provider={provider} now={now}><Text>bars</Text></AccountStatus>;
  const view = await render(shown({ kind: 'blocked', message: 'Subscription paused until its unpaid invoice is paid', reason: 'subscriptionPaused' }));
  expect(view.getByText('Subscription paused until its unpaid invoice is paid')).toBeTruthy(); expect(view.queryByText('bars')).toBeNull();
  await fireEvent.press(view.getByRole('button', { name: 'Open billing' })); expect(open).toHaveBeenCalledWith('https://claude.ai/settings/billing');
  const windows = [{ kind: 'session' as const, label: 'Session', usedPercent: 0, windowMinutes: 300 }], error = 'Claude usage request failed (429)';
  await view.rerender(shown({ kind: 'windows', windows, failedRead: { error, readAt: now - 8 * hour, retryAt: null } }));
  expect(view.queryByText('bars')).toBeNull(); expect(view.getByText(/^Usage could not be read since .+: Claude usage request failed \(429\)\.$/)).toBeTruthy();
  await view.rerender(shown({ kind: 'windows', windows, failedRead: { error, readAt: now - hour, retryAt: null } }));
  expect(view.getByText('bars')).toBeTruthy(); expect(view.getByText('Usage from 1h ago: Claude usage request failed (429).')).toBeTruthy();
});
test('exhausted Codex credits and a Go key without a plan each offer their own provider page', async () => {
  const open = jest.spyOn(Linking, 'openURL').mockResolvedValue(true);
  const shown = (provider: string, reason: 'creditsExhausted' | 'noSubscription', message: string) =>
    <AccountStatus account={{ status: 'ok' }} usage={{ kind: 'blocked', message, reason }} tokens={tokens} renderAction={renderAction} clock="24h" provider={provider}><Text>bars</Text></AccountStatus>;
  const view = await render(shown('codex', 'creditsExhausted', 'Your workspace is out of credits. Add credits to continue.'));
  expect(view.queryByText('bars')).toBeNull();
  await fireEvent.press(view.getByRole('button', { name: 'Add credits' })); expect(open).toHaveBeenLastCalledWith('https://chatgpt.com/settings/usage');
  await view.rerender(shown('opencode', 'noSubscription', 'No OpenCode Go subscription'));
  await fireEvent.press(view.getByRole('button', { name: 'See plans' })); expect(open).toHaveBeenLastCalledWith('https://opencode.ai/go');
  await view.rerender(shown('codex', 'creditsExhausted', 'Codex refused the current access token') );
  expect(view.queryByText('Open billing')).toBeNull();
});
test('busy pairing disables submit and paste while field edits stay controlled', async () => {
  const change = jest.fn(), submit = jest.fn(), paste = jest.fn();
  const view = await render(<PairingForm value="https://host/pair#code=x" error="Expired" busy={false} onChange={change} onSubmit={submit} onPaste={paste} />);
  await fireEvent.changeText(view.getByLabelText('Pairing link'), 'new'); expect(change).toHaveBeenCalledWith('new');
  await view.rerender(<PairingForm value="new" busy onChange={change} onSubmit={submit} onPaste={paste} />);
  expect(view.queryByRole('alert')).toBeNull(); await fireEvent.press(view.getByLabelText('Continue')); await fireEvent.press(view.getByLabelText('Paste')); expect(submit).not.toHaveBeenCalled(); expect(paste).not.toHaveBeenCalled();
});


const question = { kind: 'question' as const, question: { requestId: 'q-real', title: 'Destination', questions: [{ id: 'dest', prompt: 'Choose destination', options: [{ id: 'a', label: 'Atlas' }, { id: 'b', label: 'Boreal' }], multiSelect: false, allowCustom: false }] } };
test('answers with the protocol option ID under its question ID', async () => {
  const answer = jest.fn(), view = await render(<RequestActions {...shape} request={question} pending={false} onApprove={jest.fn()} onAnswer={answer} />);
  await fireEvent.press(view.getByText('Boreal')); await fireEvent.press(view.getByText('Continue'));
  expect(answer).toHaveBeenCalledWith({ kind: 'answered', answers: { dest: ['b'] } });
});

test('question choices show selection and keep it visible but locked while a reply is pending', async () => {
  const answer = jest.fn();
  const palette = { ...tokens, surface: '#222', border: '#777' };
  const tree = (pending: boolean) => <RequestActions {...shape} request={question} pending={pending} tokens={palette} onApprove={jest.fn()} onAnswer={answer} />;
  const view = await render(tree(false));
  expect(view.getByRole('button', { name: 'Continue' })).toBeDisabled();
  const unselected = view.getByRole('button', { name: 'Boreal' });
  expect(unselected).toHaveStyle({ backgroundColor: palette.surface });
  await fireEvent.press(unselected);
  expect(view.getByRole('button', { name: 'Boreal', selected: true })).toHaveStyle({ backgroundColor: palette.foreground });
  expect(view.getByText('Boreal')).toHaveStyle({ color: palette.background });
  expect(view.getByRole('button', { name: 'Continue' })).toBeEnabled();
  await view.rerender(tree(true));
  expect(view.getByRole('button', { name: 'Boreal', selected: true })).toBeDisabled();
  expect(view.getByRole('button', { name: 'Boreal' })).toHaveStyle({ opacity: shape.disabledOpacity, borderRadius: shape.radius });
  await fireEvent.press(view.getByRole('button', { name: 'Atlas' }));
  await fireEvent.press(view.getByRole('button', { name: 'Continue' }));
  expect(view.getByRole('button', { name: 'Boreal', selected: true })).toBeTruthy();
  expect(answer).not.toHaveBeenCalled();
  await view.rerender(tree(false));
  await fireEvent.press(view.getByRole('button', { name: 'Continue' }));
  expect(answer).toHaveBeenCalledWith({ kind: 'answered', answers: { dest: ['b'] } });
});


test('a replacement request with equal question IDs cannot submit the prior choice', async () => {
  const answer = jest.fn(), view = await render(<RequestActions {...shape} request={question} pending={false} onApprove={jest.fn()} onAnswer={answer} />);
  await fireEvent.press(view.getByText('Atlas'));
  await view.rerender(<RequestActions {...shape} request={{ ...question, question: { ...question.question, requestId: 'next' } }} pending={false} onApprove={jest.fn()} onAnswer={answer} />);
  await fireEvent.press(view.getByText('Continue')); expect(answer).not.toHaveBeenCalled();
});
