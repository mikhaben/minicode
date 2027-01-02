import { act, renderHook } from '@testing-library/react-native';
import { Directory, File, Paths } from 'expo-file-system';
import { configureHost, type HostDataSource } from '@minicode/host';
import type { BlobReadResult, ImageRef } from '@minicode/protocol';
import { fakeFileSystem } from '../testing/fakeFileSystem';
import { BLOB_CACHE_BYTES, BLOB_READS, blobFile, disposeBlobCache, evictBlobCache, IMAGE_PREVIEW_BYTES, useBlobImage, type CachedImageRef } from './blobCache';
import { hashString } from './storeKit';

const machine = 'env-a';
const PAGE = 6;
type Read = { id: string; offset: number; env?: string; signal?: AbortSignal; resolve(): void; reject(error: Error): void };
/** A daemon whose blob or file byte pages wait until the test answers them. */
function blobHost(blobs: Record<string, { bytes: number[]; mimeType?: string }>) {
  const reads: Read[] = [];
  const call = ((method: string, params: { id?: string; path?: string; offset: number }, options?: { env?: string; signal?: AbortSignal }) => {
    if (method !== 'blobs.read' && method !== 'files.readBytes') throw new Error(`unexpected ${method}`);
    const id = params.id ?? params.path!;
    const blob = blobs[id];
    return new Promise<BlobReadResult>((resolve, reject) => {
      const end = Math.min(blob.bytes.length, params.offset + PAGE);
      const data = btoa(String.fromCharCode(...blob.bytes.slice(params.offset, end)));
      reads.push({ id, offset: params.offset, env: options?.env, signal: options?.signal, reject, resolve: () => resolve({ data, mimeType: blob.mimeType ?? 'image/png', name: `${id}.png`, offset: end, size: blob.bytes.length, ...(method === 'files.readBytes' ? { eof: end === blob.bytes.length } : {}) }) });
      options?.signal?.addEventListener('abort', () => reject(new Error('aborted')));
    });
  }) as unknown as HostDataSource['call'];
  configureHost({ status: { kind: 'connecting' }, onStatus: () => () => {}, call, read: async (method, params, options) => ({ unchanged: false, value: await call(method, params, options) }), subscribe: () => ({ close() {}, restart() {}, input() {} }), onClientRequest: () => () => {}, outbox: [], onOutbox: () => () => {}, retry: async () => {} });
  return reads;
}
async function answer(reads: Read[], index = 0) {
  await act(async () => { reads[index].resolve(); for (let round = 0; round < 6; round++) await Promise.resolve(); });
}
async function drain(reads: Read[]) {
  for (let guard = 0; guard < 100; guard++) {
    const next = reads.findIndex(read => !(read as Read & { done?: boolean }).done);
    if (next < 0) return;
    (reads[next] as Read & { done?: boolean }).done = true;
    await answer(reads, next);
  }
}
afterEach(async () => {
  disposeBlobCache();
  for (let round = 0; round < 6; round++) await Promise.resolve();
});
const image = (id: string, size: number): ImageRef => ({ blobId: id, mimeType: 'image/png', name: `${id}.png`, size });
const bytes = (count: number, seed = 1) => Array.from({ length: count }, (_, index) => (index * 7 + seed) % 256);

test('path image pages are shared within a machine, isolated across machines and refreshed after unmount', async () => {
  const file = { bytes: bytes(14) };
  const reads = blobHost({ '/image.png': file });
  const ref: CachedImageRef = { path: '/image.png', name: 'image.png', mimeType: 'image/png', size: 14 };
  const first = await renderHook(() => useBlobImage(machine, ref));
  const second = await renderHook(() => useBlobImage(machine, ref));
  await drain(reads);
  expect(reads.map(read => [read.env, read.offset])).toEqual([[machine, 0], [machine, 6], [machine, 12]]);
  const uri = first.result.current.uri!;
  expect(new File(uri).bytesSync()).toEqual(Uint8Array.from(file.bytes));
  expect(second.result.current.uri).toBe(uri);
  const peer = await renderHook(() => useBlobImage('peer', ref));
  await drain(reads);
  expect(reads.slice(3).map(read => read.env)).toEqual(['peer', 'peer', 'peer']);
  expect(peer.result.current.uri).not.toBe(uri);
  await first.unmount(); await second.unmount();
  expect(new File(uri).exists).toBe(false);
  file.bytes = bytes(14, 9);
  const again = await renderHook(() => useBlobImage(machine, ref));
  await drain(reads);
  expect(reads.slice(6).map(read => read.offset)).toEqual([0, 6, 12]);
  expect(new File(again.result.current.uri!).bytesSync()).toEqual(Uint8Array.from(file.bytes));
});

test.each([0, 1])('a failed path image read after %i pages publishes no file and retries only after unmount', async pages => {
  const reads = blobHost({ '/gone.png': { bytes: bytes(10) } });
  const ref: CachedImageRef = { path: '/gone.png', name: 'gone.png', mimeType: 'image/png', size: 10 };
  const hook = await renderHook(() => useBlobImage(machine, ref));
  if (pages) await answer(reads, 0);
  await act(async () => { reads[pages].reject(new Error('file unavailable')); for (let round = 0; round < 6; round++) await Promise.resolve(); });
  expect(hook.result.current.state).toBe('error');
  expect(fakeFileSystem.files().filter(uri => uri.includes('/blobs/'))).toEqual([]);
  await hook.rerender(undefined);
  expect(reads).toHaveLength(pages + 1);
  await hook.unmount();
  await renderHook(() => useBlobImage(machine, ref));
  expect(reads).toHaveLength(pages + 2);
});

test('a path image over the preview limit names the limit without reading automatically', async () => {
  const reads = blobHost({ '/big.png': { bytes: bytes(3) } });
  const hook = await renderHook(() => useBlobImage(machine, { path: '/big.png', name: 'big.png', mimeType: 'image/png', size: IMAGE_PREVIEW_BYTES + 1 }));
  expect(hook.result.current).toMatchObject({ state: 'too-large', error: 'Image too large to preview: image_preview_bytes=20971520, asked for 20971521' });
  expect(reads).toHaveLength(0);
});

// Perf test 17 (D49, PC-17). Defects: duplicate reads per row, a data URI in state, a remount that
// reads again although the file is cached.
test('one read per blob for every row showing it, a file:// URI, and a remount served from the file', async () => {
  const reads = blobHost({ a: { bytes: bytes(14) } });
  const ref = image('a', 14);
  const first = await renderHook(() => useBlobImage(machine, ref));
  const second = await renderHook(() => useBlobImage(machine, ref));
  expect(first.result.current.state).toBe('loading');
  await drain(reads);
  expect(reads.map(read => read.offset)).toEqual([0, 6, 12]);
  expect(first.result.current).toMatchObject({ state: 'ready', uri: blobFile(machine, 'a').uri });
  expect(second.result.current.uri).toBe(first.result.current.uri);
  expect(first.result.current.uri).toMatch(/^file:\/\//);
  expect(new File(first.result.current.uri!).bytesSync()).toEqual(Uint8Array.from(bytes(14)));
  await first.unmount(); await second.unmount();
  const again = await renderHook(() => useBlobImage(machine, ref));
  expect(again.result.current.state).toBe('ready');
  expect(reads).toHaveLength(3);
});

// Perf test 17. Defect: unbounded concurrency starves session deltas.
test('at most two blob reads run at once', async () => {
  const reads = blobHost(Object.fromEntries(['p', 'q', 'r', 's', 't'].map(id => [id, { bytes: bytes(3) }])));
  const hooks = [];
  for (const id of ['p', 'q', 'r', 's', 't']) hooks.push(await renderHook(() => useBlobImage(machine, image(id, 3))));
  expect(BLOB_READS).toBe(2);
  expect(reads.map(read => read.id)).toEqual(['p', 'q']);
  await answer(reads, 0);
  expect(reads.map(read => read.id)).toEqual(['p', 'q', 'r']);
  await drain(reads);
  expect(reads.map(read => read.id)).toEqual(['p', 'q', 'r', 's', 't']);
  for (const hook of hooks) expect(hook.result.current.state).toBe('ready');
});

// Perf test 17. Defect: a silent cap, or a 20 MiB image decoded without asking.
test('an image over 20 MiB waits for Load and names the limit', async () => {
  const reads = blobHost({ big: { bytes: bytes(3) } });
  const hook = await renderHook(() => useBlobImage(machine, image('big', IMAGE_PREVIEW_BYTES + 1)));
  expect(hook.result.current).toMatchObject({ state: 'too-large', error: 'Image too large to preview: image_preview_bytes=20971520, asked for 20971521' });
  expect(reads).toHaveLength(0);
  await act(async () => { hook.result.current.load(); });
  expect(hook.result.current.state).toBe('loading');
  expect(reads.map(read => read.id)).toContain('big');
  expect(reads.filter(read => read.offset === 0)).toHaveLength(1);
});

// D71. Defects: a failed read leaves a partial file that later counts as a cache hit, or the
// failure sticks so a remount never reads again.
test('a read failing after its first page leaves no file, and a remount reads again', async () => {
  const reads = blobHost({ torn: { bytes: bytes(10) } });
  const ref = image('torn', 10);
  const hook = await renderHook(() => useBlobImage(machine, ref));
  await answer(reads, 0);
  const part = new File(blobFile(machine, 'torn').uri + '.part');
  expect(part.exists).toBe(true);
  await act(async () => { reads[1].reject(new Error('connection lost')); for (let round = 0; round < 6; round++) await Promise.resolve(); });
  expect(hook.result.current).toMatchObject({ state: 'error', error: 'connection lost' });
  expect(fakeFileSystem.files().filter(uri => uri.includes('/blobs/'))).toEqual([]);
  await hook.unmount();
  const again = await renderHook(() => useBlobImage(machine, ref));
  expect(again.result.current.state).toBe('loading');
  expect(reads.map(read => read.offset)).toEqual([0, 6, 0]);
  for (const read of reads.slice(0, 2)) (read as Read & { done?: boolean }).done = true;
  await drain(reads);
  expect(again.result.current.state).toBe('ready');
  // A type the image view cannot show fails before anything is published.
  const html = blobHost({ page: { bytes: bytes(3), mimeType: 'text/html' } });
  const wrong = await renderHook(() => useBlobImage(machine, image('page', 3)));
  await answer(html, 0);
  expect(wrong.result.current.state).toBe('error');
  expect(blobFile(machine, 'page').exists).toBe(false);
});

// Root E36. Defect: a cache keyed by blob id alone serves one machine's bytes for another's image.
test('two machines with the same blob id read and cache separately', async () => {
  const reads = blobHost({ same: { bytes: bytes(3) } });
  const one = await renderHook(() => useBlobImage('one', image('same', 3)));
  const two = await renderHook(() => useBlobImage('two', image('same', 3)));
  await drain(reads);
  expect(reads).toHaveLength(2);
  expect(one.result.current.uri).not.toBe(two.result.current.uri);
  expect(one.result.current.uri).toContain(hashString('one'));
});

// Root D18. Defect: a read of a disconnected machine keeps running and publishes after it is gone.
test('disposing a machine aborts its reads and deletes their part files', async () => {
  const reads = blobHost({ slow: { bytes: bytes(10) } });
  const hook = await renderHook(() => useBlobImage(machine, image('slow', 10)));
  await answer(reads, 0);
  disposeBlobCache(machine);
  await act(async () => { for (let round = 0; round < 6; round++) await Promise.resolve(); });
  expect(reads[1].signal?.aborted).toBe(true);
  expect(hook.result.current.state).toBe('loading');
  expect(fakeFileSystem.files().filter(uri => uri.includes('/blobs/'))).toEqual([]);
});

function seed(name: string, size: number, directory = hashString('old')) {
  const folder = new Directory(Paths.cache, 'blobs', directory);
  folder.create({ intermediates: true, idempotent: true });
  const file = new File(folder, name);
  file.write(new Uint8Array(size));
  return file;
}

// Perf test 18 (PC-18). Files from earlier runs rank by modification time, then name; the fake
// file system has no modification time, so names give the age here. Defects: unbounded growth,
// the newest image evicted first, or a stale part file kept forever.
test('eviction removes the oldest files down to 256 MiB and deletes stray part files', () => {
  const oldest = seed('a', 128 * 1024 * 1024);
  const middle = seed('b', 128 * 1024 * 1024);
  const newest = seed('c', 1);
  const stray = seed('d.part', 5);
  expect(BLOB_CACHE_BYTES).toBe(256 * 1024 * 1024);
  evictBlobCache();
  expect([oldest.exists, middle.exists, newest.exists, stray.exists]).toEqual([false, true, true, false]);
  evictBlobCache();
  expect(middle.exists).toBe(true);
});

// Recently shown images outrank files from earlier runs. Defect: eviction by name or size only.
test('an image used in this run outlives older files', async () => {
  const reads = blobHost({ used: { bytes: bytes(6) } });
  const hook = await renderHook(() => useBlobImage(machine, image('used', 6)));
  await drain(reads);
  expect(hook.result.current.state).toBe('ready');
  // Named to sort after the used file, so only last use can save it.
  const old = seed('zzz', 6, hashString(machine));
  evictBlobCache(6);
  expect(old.exists).toBe(false);
  expect(blobFile(machine, 'used').exists).toBe(true);
});

test('a remount reloads a purged file even while another view holds its cache entry', async () => {
  const reads = blobHost({ purged: { bytes: bytes(3) } });
  const ref = image('purged', 3);
  const first = await renderHook(() => useBlobImage(machine, ref));
  await drain(reads);
  blobFile(machine, 'purged').delete();
  const second = await renderHook(() => useBlobImage(machine, ref));
  expect(second.result.current.state).toBe('loading');
  expect(reads).toHaveLength(2);
  await drain(reads);
  expect(first.result.current.state).toBe('ready');
  expect(second.result.current.uri).toBe(blobFile(machine, 'purged').uri);
  expect(blobFile(machine, 'purged').bytesSync()).toEqual(Uint8Array.from(bytes(3)));
});

test('an incomplete cached file is read again instead of published as an image', async () => {
  const reads = blobHost({ short: { bytes: bytes(6) } });
  seed('short', 3, hashString(machine));
  const hook = await renderHook(() => useBlobImage(machine, image('short', 6)));
  expect(hook.result.current.state).toBe('loading');
  await drain(reads);
  expect(blobFile(machine, 'short').size).toBe(6);
  expect(hook.result.current.state).toBe('ready');
});

// L1 note images (desktop `readNoteImage`). A note names its image only as `blob:<id>`, with no
// type or size. Defects: such a ref refused before any read, a non-image blob shown as an image,
// or a cached file read again on every mount.
test('a note image ref without type or size reads once, caches, and refuses a non-image', async () => {
  const reads = blobHost({ 'note-shot': { bytes: bytes(10) }, 'note-text': { bytes: bytes(4), mimeType: 'text/plain' } });
  const ref: CachedImageRef = { blobId: 'note-shot', name: 'shot' };
  const first = await renderHook(() => useBlobImage(machine, ref));
  expect(first.result.current.state).toBe('loading');
  await drain(reads);
  expect(first.result.current.state).toBe('ready');
  expect(new File(first.result.current.uri!).bytesSync()).toEqual(Uint8Array.from(bytes(10)));
  await first.unmount();
  const again = await renderHook(() => useBlobImage(machine, ref));
  expect(again.result.current.state).toBe('ready');
  expect(reads).toHaveLength(2);

  const text = await renderHook(() => useBlobImage(machine, { blobId: 'note-text', name: 'notes' }));
  await drain(reads);
  expect(text.result.current).toMatchObject({ state: 'error', error: expect.stringContaining('unsupported type text/plain') });
});
