import { StyleSheet, Text } from 'react-native';
import { act, render, screen } from '@testing-library/react-native';
import { FilePreviewPage } from './FilePreview';
import { HostError } from '@minicode/host';

const page = (call: jest.Mock, file: { name: string; path: string }) => <FilePreviewPage host={{ call }} environmentId="m" file={file} top={0} bottom={0}
  background="#000" spinner="#fff" title={{}} body={{}} mono={{}} close={<Text>Close</Text>} markdown={text => <Text>{`rendered ${text}`}</Text>} />;

// Defect: a read fails blank, or the page has no way out while it reads or after it fails.
test('a failed read says why and keeps the close button', async () => {
  await render(page(jest.fn().mockRejectedValue(new Error('No such file')), { name: 'a.txt', path: '/a.txt' }));
  await act(async () => {});
  expect(screen.getByText('No such file')).toBeOnTheScreen();
  expect(screen.getByText('Close')).toBeOnTheScreen();
});

// Defect: Markdown shows as source, or text goes through the Markdown renderer and changes what the file says.
test('Markdown renders and other text shows as it is, line by line', async () => {
  const call = jest.fn().mockResolvedValue({ content: '# one\ntwo' });
  const view = await render(page(call, { name: 'a.md', path: '/a.md' }));
  await act(async () => {});
  expect(screen.getByText('rendered # one\ntwo')).toBeOnTheScreen();
  await view.rerender(page(call, { name: 'a.txt', path: '/a.txt' }));
  await act(async () => {});
  expect(screen.getByText('# one')).toBeOnTheScreen();
  expect(screen.getByText('two')).toBeOnTheScreen();
});

test.each(['icon.svg', 'notes.custom', 'LICENSE'])('%s shows its source rather than a blank preview', async name => {
  await render(page(jest.fn().mockResolvedValue({ content: '<svg/>\nplain source' }), { name, path: `/p/${name}` }));
  expect(await screen.findByText('<svg/>')).toBeOnTheScreen();
  expect(screen.getByText('plain source')).toBeOnTheScreen();
  expect(screen.getByText('Close')).toBeOnTheScreen();
});

test('binary files show their byte count and remain closable', async () => {
  const call = jest.fn().mockRejectedValueOnce(new HostError('Binary data', { wire: { code: 'bad_request', message: 'Binary data', reason: 'binary_file', retryable: false, uncertain: false } }))
    .mockResolvedValueOnce({ files: [{ path: '/p/archive.bin', size: 4 }] });
  await render(page(call, { name: 'archive.bin', path: '/p/archive.bin' }));
  expect(await screen.findByText('Binary file, 4 bytes')).toBeOnTheScreen();
  expect(screen.queryByTestId('file-preview-text')).not.toBeOnTheScreen();
  expect(screen.getByText('Close')).toBeOnTheScreen();
});

test("the file name is right-aligned by default and an app's title style can place it on the left", async () => {
  const call = jest.fn().mockResolvedValue({ content: 'x' });
  const view = await render(page(call, { name: 'a.txt', path: '/a.txt' }));
  expect(StyleSheet.flatten(screen.getByRole('header', { name: 'a.txt' }).props.style).textAlign).toBe('right');
  await view.rerender(<FilePreviewPage host={{ call }} environmentId="m" file={{ name: 'a.txt', path: '/a.txt' }} top={0} bottom={0}
    background="#000" spinner="#fff" title={{ textAlign: 'left' }} body={{}} mono={{}} close={<Text>Close</Text>} markdown={text => <Text>{text}</Text>} />);
  expect(StyleSheet.flatten(screen.getByRole('header', { name: 'a.txt' }).props.style).textAlign).toBe('left');
});
