import 'expo';
import '../app/runtime';
import { StyleSheet } from 'react-native';
import { render, screen } from '@testing-library/react-native';
import * as SafeArea from 'react-native-safe-area-context';
import { ThemeProvider } from '../theme/ThemeProvider';
import { FileScreen } from './FileScreen';

const open = () => render(<ThemeProvider>
  <FileScreen route={{ key: 'file', name: 'File', params: { machine: 'm', file: { name: 'a-very-long-screenshot-name-from-the-desktop.png', path: '/tmp/a.png' } } } as never}
    navigation={{ goBack: () => {} } as never} />
</ThemeProvider>);

beforeEach(() => { jest.spyOn(SafeArea, 'useSafeAreaInsets').mockReturnValue({ top: 59, bottom: 34, left: 0, right: 0 }); });
afterEach(() => { jest.restoreAllMocks(); });

test('in its page sheet the preview puts the file name top left, cut short on one line, and Close at the top', async () => {
  await open();
  const name = screen.getByRole('header', { name: 'a-very-long-screenshot-name-from-the-desktop.png' });
  expect(StyleSheet.flatten(name.props.style).textAlign).toBe('left');
  expect(name.props.numberOfLines).toBe(1);
  let bar = name.parent;
  while (bar && StyleSheet.flatten(bar.props.style)?.position !== 'absolute') bar = bar.parent;
  expect(StyleSheet.flatten(bar!.props.style).top).toBe(8);
});
