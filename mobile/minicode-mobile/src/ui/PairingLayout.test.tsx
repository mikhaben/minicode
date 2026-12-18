import { render, screen, within } from '@testing-library/react-native';
import { Text } from 'react-native';
import * as SafeArea from 'react-native-safe-area-context';
import { PairingLayout } from './PairingLayout';

afterEach(() => { jest.restoreAllMocks(); });

test('the introduction takes the spare height while actions stay outside it at the safe-area bottom', async () => {
  jest.spyOn(SafeArea, 'useSafeAreaInsets').mockReturnValue({ top: 44, bottom: 34, left: 0, right: 0 });
  await render(<PairingLayout actions={<Text>Pair</Text>}><Text>Introduction</Text></PairingLayout>);
  const introduction = screen.getByTestId('pairing-introduction');
  const actions = screen.getByTestId('pairing-actions');
  expect(introduction).toHaveStyle({ flex: 1, justifyContent: 'center' });
  expect(within(introduction).queryByText('Pair')).toBeNull();
  expect(within(actions).getByText('Pair')).toBeOnTheScreen();
  expect(screen.getByTestId('pairing-layout').props.contentContainerStyle).toEqual(expect.arrayContaining([expect.objectContaining({ paddingTop: 44 + 56 + 12, paddingBottom: 38 })]));
});
