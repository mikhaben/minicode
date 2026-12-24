import { fireEvent, render, screen } from '@testing-library/react-native';
import { FileOpenProvider } from '@minicode/ui-native';
import { MessageAttachments } from './MessageAttachments';

test.each([
  ['icon.svg', 'image/svg+xml'],
  ['demo.mp4', 'video/mp4'],
  ['installer.dmg', 'application/octet-stream'],
  ['notes.custom', 'application/octet-stream'],
  ['archive.bin', 'application/octet-stream'],
])('a sent %s opens the shared read-only file page', async (name, mimeType) => {
  const openFile = jest.fn();
  const file = { name, mimeType, kind: 'file' as const, path: `/synthetic/${name}`, size: 4 };
  await render(<FileOpenProvider value={{ openFile, openReference: jest.fn() }}>
    <MessageAttachments machineKey="remote" attachments={[file]} />
  </FileOpenProvider>);
  await fireEvent.press(screen.getByRole('button', { name: `View ${name}` }));
  expect(openFile).toHaveBeenCalledWith(file);
});
