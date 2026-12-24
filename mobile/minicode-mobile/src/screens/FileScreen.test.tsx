import 'expo';
import '../app/runtime';
import { StyleSheet } from 'react-native';
import * as Clipboard from 'expo-clipboard';
import { fireEvent, render, screen } from '@testing-library/react-native';
import * as SafeArea from 'react-native-safe-area-context';
import { resetFilePreviewSessionModes, type FilePreviewFile } from '@minicode/core';
import { host } from '@minicode/host';
import { ThemeProvider } from '../theme/ThemeProvider';
import { FileScreen } from './FileScreen';

const open = (file: FilePreviewFile = { name: 'a-very-long-screenshot-name-from-the-desktop.png', path: '/tmp/a.png' }) =>
  render(<ThemeProvider>
    <FileScreen route={{ key: 'file', name: 'File', params: { machine: 'm', file } } as never}
      navigation={{ goBack: () => {} } as never} />
  </ThemeProvider>);

beforeEach(() => {
  resetFilePreviewSessionModes();
  jest.spyOn(SafeArea, 'useSafeAreaInsets').mockReturnValue({ top: 59, bottom: 34, left: 0, right: 0 });
});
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

test('shows Source/Preview switcher for HTML/SVG/MD and supports safe Copy path for unsupported files', async () => {
  const call = jest.spyOn(host, 'call').mockImplementation(async (method: string) => {
    if (method === 'files.readText') return { content: '<h1>Status</h1><p>Ready</p>' } as never;
    if (method === 'files.inspect') return { files: [{ path: '/tmp/App.dmg', name: 'App.dmg', size: 4096, isDir: false }] } as never;
    throw new Error(`unexpected ${method}`);
  });
  const htmlView = await open({ name: 'status.html', path: '/tmp/status.html' });
  expect(await screen.findByTestId('html-preview-static')).toBeOnTheScreen();
  expect(screen.getByTestId('file-preview-mode-switch')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('tab', { name: 'Source' }));
  expect(await screen.findByTestId('file-preview-text')).toBeOnTheScreen();
  await htmlView.unmount();

  const copy = jest.spyOn(Clipboard, 'setStringAsync').mockResolvedValue(true);
  const dmgView = await open({ name: 'App.dmg', path: '/tmp/App.dmg' });
  expect(await screen.findByTestId('file-preview-unsupported')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Copy path' }));
  expect(copy).toHaveBeenCalledWith('/tmp/App.dmg');
  await dmgView.unmount();

  const mp4 = new Uint8Array(60);
  mp4.set([0x00, 0x00, 0x00, 0x18, 0x66, 0x74, 0x79, 0x70, 0x69, 0x73, 0x6f, 0x6d], 0);
  call.mockImplementation(async (method: string) => {
    if (method === 'files.inspect') return { files: [{ path: '/tmp/demo.mp4', name: 'demo.mp4', size: 60, isDir: false }] } as never;
    if (method === 'files.stat') return { files: [{ path: '/tmp/demo.mp4', mtimeMs: 1 }] } as never;
    if (method === 'files.readBytes') return { data: Buffer.from(mp4).toString('base64'), offset: 60, size: 60, eof: true } as never;
    throw new Error(`unexpected ${method}`);
  });
  const videoView = await open({ name: 'demo.mp4', path: '/tmp/demo.mp4' });
  expect(await screen.findByTestId('file-preview-video-confirm')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Copy path' }));
  expect(copy).toHaveBeenCalledWith('/tmp/demo.mp4');
  await fireEvent.press(screen.getByRole('button', { name: 'Load video' }));
  expect(await screen.findByTestId('file-preview-video-view')).toBeOnTheScreen();
  await videoView.unmount();
  call.mockRestore();
});
