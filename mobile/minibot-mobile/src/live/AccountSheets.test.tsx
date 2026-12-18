import type { ComponentProps } from 'react';
import { act, fireEvent, render } from '@testing-library/react-native';
import { AccountPickerSheet, AddAccountSheet } from './AccountSheets';
import { providerLoginsView } from '@minicode/core';
import { accountPreviewFixtures } from '@minicode/minibot/demo';
import { useRuntime } from './runtime';

jest.mock('./runtime', () => ({ ...jest.requireActual('./runtime'), useRuntime: jest.fn() }));

test('shows only available destinations, without a current-place Now row, and confirms the selected place', async () => {
  const snapshot = accountPreviewFixtures('accounts-several').accounts.codex;
  const view = providerLoginsView('codex', snapshot, {}, {});
  const login = view.logins[1];
  const resolve = jest.fn();
  const rendered = await render(<AccountPickerSheet {...{ view, login, action: 'move', resolve, onClose: jest.fn() } as unknown as ComponentProps<typeof AccountPickerSheet>} />);
  expect(rendered.getAllByRole('radio').map(row => row.props.accessibilityLabel)).toEqual(['Codex']);
  expect(rendered.queryByText(/Now/)).toBeNull();
  expect(rendered.getByText('Leaves Pi without a login.')).toBeOnTheScreen();
  await fireEvent.press(rendered.getByRole('button', { name: /^Move( and stop [0-9]+)?$/ }));
  expect(resolve).toHaveBeenCalledWith({ placeId: 'default', keepRunning: false });
});

// Review A-F3; Minicode desktop cancels a sign-in it abandons, including a start that lands after the user left
// (AccountsSettingsPage.tsx beginSignIn and onCancelSignIn). Defects: Back or closing leaves the daemon's sign-in running.
test.each(['back', 'close while starting'] as const)('cancels the sign-in it leaves on %s', async mode => {
  let finish!: (value: unknown) => void;
  const call = jest.fn().mockImplementation((method: string) => method === 'accounts.signin.start'
    ? mode === 'back' ? Promise.resolve({ signinId: 'synthetic-sign-in', url: null }) : new Promise(resolve => { finish = resolve; })
    : Promise.resolve({}));
  jest.mocked(useRuntime).mockReturnValue({ host: { call }, machines: { subscribe: () => ({ close() {}, restart() {}, input() {} }) } } as unknown as ReturnType<typeof useRuntime>);
  const props = { env: 'synthetic', provider: 'codex', resolve: () => {}, onClose: () => {} } as unknown as ComponentProps<typeof AddAccountSheet>;
  const view = await render(<AddAccountSheet {...props} />);
  await fireEvent.press(view.getByLabelText('Use a device code'));
  if (mode === 'back') await fireEvent.press(view.getByText('Back'));
  await view.unmount();
  if (mode === 'close while starting') await act(async () => finish({ signinId: 'synthetic-sign-in', url: null }));
  expect(call.mock.calls.filter(([method]) => method === 'accounts.signin.cancel').map(([, params]) => params)).toEqual([{ signinId: 'synthetic-sign-in' }]);
});
