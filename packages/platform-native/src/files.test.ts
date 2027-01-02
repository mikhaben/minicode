import { File } from 'expo-file-system';
import type { HostDataSource } from '@minicode/host';
import { base64, createUploadQueue } from './files';
jest.mock('expo-file-system', () => ({ File: jest.fn() }));

test('one upload queue captures machines before waiting, sends real core chunks and closes every file', async () => {
  const closes = [jest.fn(), jest.fn()]; let opened = 0;
  jest.mocked(File).mockImplementation(() => ({ size: 3, open: () => ({ offset: 0, readBytes: () => new Uint8Array([1, 2, 3]), close: closes[opened++] }) }) as unknown as File);
  let release!: () => void;
  let started!: () => void;
  const began = new Promise<void>(resolve => { started = resolve; });
  const calls: { env: string; data: string }[] = [];
  const call = jest.fn(async (_method, params, options) => {
    calls.push({ env: options.env, data: params.data });
    if (calls.length === 1) { started(); await new Promise<void>(resolve => { release = resolve; }); }
    return { offset: 3, complete: true };
  });
  const queue = createUploadQueue({ call } as unknown as HostDataSource), abort = new AbortController();
  const first = queue.upload({ uri: 'synthetic:a', name: 'a.txt', mimeType: 'text/plain' }, { environmentId: 'a', signal: abort.signal });
  const options = { environmentId: 'b', signal: abort.signal };
  const second = queue.upload({ uri: 'synthetic:b', name: 'b.txt', mimeType: 'text/plain' }, options);
  options.environmentId = 'changed'; await began;
  expect(calls).toEqual([{ env: 'a', data: 'AQID' }]); release(); await first; await second;
  expect(calls).toEqual([{ env: 'a', data: 'AQID' }, { env: 'b', data: 'AQID' }]);
  for (const close of closes) expect(close).toHaveBeenCalledTimes(1); queue.dispose();
});
test('disposing an upload source rejects a late receipt even when the transport ignores cancellation', async () => {
  const close = jest.fn();
  jest.mocked(File).mockImplementation(() => ({ size: 3, open: () => ({ offset: 0, readBytes: () => new Uint8Array([1, 2, 3]), close }) }) as unknown as File);
  let answer!: (value: { offset: number; complete: boolean }) => void, started!: () => void;
  const began = new Promise<void>(resolve => { started = resolve; });
  const call = jest.fn(() => { started(); return new Promise(resolve => { answer = resolve; }); });
  const queue = createUploadQueue({ call } as unknown as HostDataSource), abort = new AbortController();
  const result = queue.upload({ uri: 'synthetic:late', name: 'late.txt', mimeType: 'text/plain' }, { environmentId: 'a', signal: abort.signal });
  await began; queue.dispose(); answer({ offset: 3, complete: true });
  await expect(result).rejects.toThrow('Upload cancelled'); expect(close).toHaveBeenCalledTimes(1);
});
test('a full upload chunk is encoded without walking its bytes one by one', () => {
  const chunk = Uint8Array.from({ length: 512 * 1024 }, (_, index) => index * 31);
  const expected = Buffer.from(chunk).toString('base64');
  const walk = jest.spyOn(Object.getPrototypeOf(Uint8Array.prototype), Symbol.iterator as never);
  const encoded = base64(chunk);
  const walks = walk.mock.calls.length;
  walk.mockRestore();
  expect(encoded === expected).toBe(true);
  expect(walks).toBe(0);
});
