import 'expo';
import '../app/runtime';
import { act, fireEvent, render, screen } from '@testing-library/react-native';
import { host } from '@minicode/host';
import type { AccountView, SignInProgress } from '@minicode/protocol';
import type { LoginProvider } from '@minicode/core';
import { CodeSignInSheet, SecretSheet } from './SignInSheets';

const login: AccountView = { id: 'fake-key', provider: 'opencode', kind: 'key', identityKey: 'opencode/fake-key', placeIds: [], pooled: true, status: 'ok', createdAt: 0 };
afterEach(() => jest.restoreAllMocks());

test.each([undefined, 'existing-key'])('submits a non-prefixed OpenCode secret for account %s to the selected machine', async accountId => {
  const call = jest.spyOn(host, 'call').mockResolvedValue(login);
  const resolve = jest.fn();
  await render(<SecretSheet machine="gateway" provider="opencode" accountId={accountId} data={undefined} resolve={resolve} />);
  if (!accountId) await fireEvent.changeText(screen.getByLabelText('Name'), ' Work ');
  await fireEvent.changeText(screen.getByLabelText('API key'), ' fake\nkey without-prefix ');
  await fireEvent.press(screen.getByRole('button', { name: accountId ? 'Replace' : 'Add' }));
  expect(call).toHaveBeenCalledWith(accountId ? 'accounts.replaceToken' : 'accounts.addToken', {
    provider: 'opencode', ...(accountId ? { accountId } : {}), token: 'fakekeywithout-prefix',
  }, { env: 'gateway' });
  expect(resolve).toHaveBeenCalledWith({ login, name: accountId ? '' : 'Work' });
  expect(screen.getByLabelText('API key').props.placeholder).not.toContain('oc_sk_');
});

test.each([
  ['opencode', ' \n\t '], ['claude', 'sk-ant-oat'], ['codex', ' at- \n'],
  ['claude', 'wrong-fake-token'], ['codex', 'wrong-fake-token'],
] as [LoginProvider, string][])('does not submit invalid %s structure %j', async (provider, value) => {
  const call = jest.spyOn(host, 'call').mockResolvedValue(login);
  await render(<SecretSheet machine="gateway" provider={provider} data={undefined} resolve={jest.fn()} />);
  await fireEvent.changeText(screen.getByLabelText(provider === 'opencode' ? 'API key' : 'Setup token'), value);
  await fireEvent.press(screen.getByRole('button', { name: 'Add' }));
  expect(call).not.toHaveBeenCalled();
});

test.each([['claude', 'sk-ant-oat-fake'], ['codex', 'at-fake']] as const)('still accepts a %s prefix with suffix', async (provider, token) => {
  const call = jest.spyOn(host, 'call').mockResolvedValue({ ...login, provider });
  await render(<SecretSheet machine="gateway" provider={provider} data={undefined} resolve={jest.fn()} />);
  await fireEvent.changeText(screen.getByLabelText('Setup token'), token);
  await fireEvent.press(screen.getByRole('button', { name: 'Add' }));
  expect(call).toHaveBeenCalledWith('accounts.addToken', { provider, token }, { env: 'gateway' });
});

test('a backend probe rejection keeps the secret editable and allows retry without changing the machine', async () => {
  const call = jest.spyOn(host, 'call').mockRejectedValueOnce(new Error('Fake probe refused')).mockResolvedValue(login);
  const resolve = jest.fn();
  await render(<SecretSheet machine="gateway" provider="opencode" accountId="existing-key" data={undefined} resolve={resolve} />);
  const input = screen.getByLabelText('API key');
  await fireEvent.changeText(input, 'fake-key-one');
  await fireEvent.press(screen.getByRole('button', { name: 'Replace' }));
  expect(screen.getByRole('alert')).toHaveTextContent('Fake probe refused');
  expect(input.props.editable).toBe(true);
  expect(resolve).not.toHaveBeenCalled();
  await fireEvent.changeText(input, 'fake-key-two');
  expect(screen.queryByRole('alert')).toBeNull();
  await fireEvent.press(screen.getByRole('button', { name: 'Replace' }));
  expect(call).toHaveBeenLastCalledWith('accounts.replaceToken', { provider: 'opencode', accountId: 'existing-key', token: 'fake-key-two' }, { env: 'gateway' });
  expect(resolve).toHaveBeenCalledWith({ login, name: '' });
});

test('a sign-in whose start answers after the sheet closed is cancelled on the machine', async () => {
  let answer!: (progress: SignInProgress) => void;
  const call = jest.spyOn(host, 'call').mockImplementation(((method: string) => method === 'accounts.signin.start'
    ? new Promise<SignInProgress>(resolve => { answer = resolve; })
    : Promise.resolve({})) as never);
  jest.spyOn(host, 'subscribe').mockReturnValue({ close() {}, restart() {}, input() {} });
  const sheet = await render(<CodeSignInSheet machine="gateway" provider="antigravity" data={undefined} resolve={jest.fn()} />);
  expect(screen.getByRole('button', { name: 'Open sign-in page' })).toBeDisabled();
  await sheet.unmount();
  await act(async () => answer({ signinId: 'late-start', provider: 'antigravity', flow: 'code', state: 'waiting', url: null } as SignInProgress));
  expect(call).toHaveBeenCalledWith('accounts.signin.cancel', { signinId: 'late-start' }, { env: 'gateway' });
});
