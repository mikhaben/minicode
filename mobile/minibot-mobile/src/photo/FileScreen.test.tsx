import { Platform, StyleSheet } from 'react-native';
import * as Clipboard from 'expo-clipboard';
import { fireEvent, render, screen } from '@testing-library/react-native';
import * as SafeArea from 'react-native-safe-area-context';
import { resetFilePreviewSessionModes, type FilePreviewFile } from '@minicode/core';
import { useRuntime } from '../live/runtime';
import { FileScreen } from './FileScreen';

jest.mock('../live/runtime', () => ({ useRuntime: jest.fn() }));

const NAME = 'a-very-long-screenshot-name-from-the-desktop.txt';
const open = async (
  file: FilePreviewFile = { name: NAME, path: '/tmp/a.txt' },
  call: jest.Mock = jest.fn().mockResolvedValue({ content: 'x' }),
) => {
  jest.mocked(useRuntime).mockReturnValue({ host: { call } } as unknown as ReturnType<typeof useRuntime>);
  const view = await render(<FileScreen route={{ key: 'file', name: 'File', params: { environmentId: 'm', file } } as never}
    navigation={{ goBack: () => {} } as never} />);
  const name = screen.getByRole('header', { name: file.name });
  let bar = name.parent;
  while (bar && StyleSheet.flatten(bar.props.style)?.position !== 'absolute') bar = bar.parent;
  return { view, name, top: StyleSheet.flatten(bar!.props.style).top };
};

beforeEach(() => {
  resetFilePreviewSessionModes();
  jest.spyOn(SafeArea, 'useSafeAreaInsets').mockReturnValue({ top: 59, bottom: 34, left: 0, right: 0 });
});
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

test('switches SVG/HTML views, handles video confirmation and copies unsupported file paths safely', async () => {
  const svgCall = jest.fn().mockResolvedValue({ content: '<svg viewBox="0 0 24 24"><rect width="24" height="24" fill="#333"/></svg>' });
  const { view } = await open({ name: 'mark.svg', path: '/tmp/mark.svg' }, svgCall);
  expect(await screen.findByTestId('file-preview-text')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('tab', { name: 'Preview' }));
  expect(await screen.findByTestId('svg-preview-canvas')).toBeOnTheScreen();
  await view.unmount();

  const videoCall = jest.fn().mockResolvedValue({ files: [{ path: '/tmp/demo.mp4', name: 'demo.mp4', size: 8192, isDir: false }] });
  const { view: videoView } = await open({ name: 'demo.mp4', path: '/tmp/demo.mp4' }, videoCall);
  expect(await screen.findByTestId('file-preview-video-confirm')).toBeOnTheScreen();
  expect(screen.getByRole('button', { name: 'Load video' })).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Copy path' }));
  expect(Clipboard.setStringAsync).toHaveBeenCalledWith('/tmp/demo.mp4');
  await videoView.unmount();
});
