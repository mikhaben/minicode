import { fireEvent, render, screen } from '@testing-library/react-native';
import { FileOpenProvider } from '@minicode/ui-native';
import { TranscriptAttachment } from './Attachment';
import { useRuntime, useLiveNavigation } from './runtime';

jest.mock('./runtime', () => ({ useRuntime: jest.fn(), useLiveNavigation: jest.fn() }));

test.each(['desktop', 'web', 'mobile', 'unknown', undefined] as const)('does not hide computer origin or invent local marks (%s)', async kind => {
  jest.mocked(useRuntime).mockReturnValue({} as ReturnType<typeof useRuntime>);
  jest.mocked(useLiveNavigation).mockReturnValue({ navigate: jest.fn() } as unknown as ReturnType<typeof useLiveNavigation>);
  const view = await render(<TranscriptAttachment environmentId="test" file={{ name: 'file.txt', kind: 'file', mimeType: 'text/plain', size: 1, ...(kind ? { origin: { kind } } : {}) }} />);
  expect(view.queryAllByLabelText('From a computer')).toHaveLength(kind === 'desktop' || kind === 'web' ? 1 : 0);
});

test.each([
  ['icon.svg', 'image/svg+xml'],
  ['demo.mp4', 'video/mp4'],
  ['installer.dmg', 'application/octet-stream'],
  ['notes.custom', 'application/octet-stream'],
  ['archive.bin', 'application/octet-stream'],
])('a sent %s opens the shared file page instead of the photo viewer', async (name, mimeType) => {
  const navigate = jest.fn(), openFile = jest.fn();
  const file = { name, mimeType, kind: 'file' as const, path: `/synthetic/${name}`, blobId: 'synthetic', size: 6 };
  const call = jest.fn().mockResolvedValue({ data: 'PHN2Zy8+', offset: 6, size: 6, mimeType, name });
  jest.mocked(useRuntime).mockReturnValue({ host: { call } } as unknown as ReturnType<typeof useRuntime>);
  jest.mocked(useLiveNavigation).mockReturnValue({ navigate } as unknown as ReturnType<typeof useLiveNavigation>);
  await render(<FileOpenProvider value={{ openFile, openReference: jest.fn() }}>
    <TranscriptAttachment environmentId="remote" file={file} />
  </FileOpenProvider>);
  await fireEvent.press(screen.getByRole('button', { name: `View ${name}` }));
  expect(openFile).toHaveBeenCalledWith(file);
  expect(navigate).not.toHaveBeenCalled();
});

test.each(['image/png', 'image/bmp', 'image/avif'])('keeps existing photo navigation for %s attachments', async mimeType => {
  const navigate = jest.fn(), openFile = jest.fn();
  const file = { name: 'photo', mimeType, kind: 'image' as const, blobId: 'synthetic', size: 6 };
  const call = jest.fn().mockResolvedValue({ data: 'PHN2Zy8+', offset: 6, size: 6, mimeType, name: file.name });
  jest.mocked(useRuntime).mockReturnValue({ host: { call } } as unknown as ReturnType<typeof useRuntime>);
  jest.mocked(useLiveNavigation).mockReturnValue({ navigate } as unknown as ReturnType<typeof useLiveNavigation>);
  await render(<FileOpenProvider value={{ openFile, openReference: jest.fn() }}>
    <TranscriptAttachment environmentId="remote" file={file} />
  </FileOpenProvider>);
  await fireEvent.press(screen.getByRole('button', { name: 'View photo' }));
  expect(navigate).toHaveBeenCalledWith('Photo', { environmentId: 'remote', attachment: file });
  expect(openFile).not.toHaveBeenCalled();
});
