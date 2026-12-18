import { File } from 'expo-file-system';
import type { HostDataSource } from '@minicode/host';
import { createMinibotUploads } from './uploads';

test('MiniBot uploads use captured machine targets and a failed native read does not poison the shared queue', async () => {
  const close = jest.fn();
  jest.mocked(File).mockImplementationOnce(() => { throw new Error('File gone'); }).mockImplementation(() => ({ size: 3, open: () => ({ offset: 0, readBytes: () => new Uint8Array([1, 2, 3]), close }) }) as unknown as File);
  const call = jest.fn(async () => ({ offset: 3, complete: true }));
  const uploads = createMinibotUploads({ call } as unknown as HostDataSource), abort = new AbortController();
  await expect(uploads.upload({ uri: 'synthetic:gone', name: 'gone.txt', mimeType: 'text/plain' }, { environmentId: 'old', signal: abort.signal })).rejects.toThrow('File gone');
  await uploads.upload({ uri: 'synthetic:ok', name: 'ok.txt', mimeType: 'text/plain' }, { environmentId: 'chosen', signal: abort.signal });
  expect(call).toHaveBeenCalledWith('blobs.upload', expect.objectContaining({ data: 'AQID', size: 3 }), expect.objectContaining({ env: 'chosen' }));
  expect(close).toHaveBeenCalledTimes(1); uploads.dispose();
});
