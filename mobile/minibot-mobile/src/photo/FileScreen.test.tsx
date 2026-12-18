import { Platform, StyleSheet } from 'react-native';
import { render, screen } from '@testing-library/react-native';
import * as SafeArea from 'react-native-safe-area-context';
import { useRuntime } from '../live/runtime';
import { FileScreen } from './FileScreen';

jest.mock('../live/runtime', () => ({ useRuntime: jest.fn() }));

const NAME = 'a-very-long-screenshot-name-from-the-desktop.txt';
const open = async () => {
  jest.mocked(useRuntime).mockReturnValue({ host: { call: jest.fn().mockResolvedValue({ content: 'x' }) } } as unknown as ReturnType<typeof useRuntime>);
  await render(<FileScreen route={{ key: 'file', name: 'File', params: { environmentId: 'm', file: { name: NAME, path: '/tmp/a.txt' } } } as never}
    navigation={{ goBack: () => {} } as never} />);
  const name = screen.getByRole('header', { name: NAME });
  let bar = name.parent;
  while (bar && StyleSheet.flatten(bar.props.style)?.position !== 'absolute') bar = bar.parent;
  return { name, top: StyleSheet.flatten(bar!.props.style).top };
};

beforeEach(() => { jest.spyOn(SafeArea, 'useSafeAreaInsets').mockReturnValue({ top: 59, bottom: 34, left: 0, right: 0 }); });
afterEach(() => { jest.restoreAllMocks(); });

test('in its iOS page sheet the preview puts the file name top left, cut short on one line, and Close at the top', async () => {
  const { name, top } = await open();
  expect(StyleSheet.flatten(name.props.style).textAlign).toBe('left');
  expect(name.props.numberOfLines).toBe(1);
  expect(top).toBe(8);
});

test('on Android, where the modal route fills the screen, the header still clears the status bar', async () => {
  jest.replaceProperty(Platform, 'OS', 'android');
  const { top } = await open();
  expect(top).toBe(67);
});
