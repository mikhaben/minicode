import { Directory, File, Paths } from 'expo-file-system';
import { readFilePreview } from '@minicode/core';
import {
  createNativePreviewMediaStorage,
  FILE_PREVIEW_MIN_FREE_DISK_BYTES,
  purgeMachinePreviewMedia,
  sweepPreviewMedia,
} from './filePreviewMedia';
import { fakeFileSystem } from './testing/fakeFileSystem';

jest.mock('expo-file-system', () => require('./testing/fakeFileSystem').expoFileSystemModule);

beforeEach(() => {
  fakeFileSystem.reset();
});

function pngBytes(total = 96): Uint8Array {
  const bytes = new Uint8Array(total);
  bytes.set([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a], 0);
  bytes.set([0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52], 8);
  bytes[19] = 16;
  bytes[23] = 16;
  return bytes;
}

test('streams multi-page media incrementally to app-private temp disk and removes it on dispose', async () => {
  const storage = createNativePreviewMediaStorage({ availableBytes: () => 512 * 1024 * 1024 });
  const payload = pngBytes(90);
  const page1 = Buffer.from(payload.subarray(0, 45)).toString('base64');
  const page2 = Buffer.from(payload.subarray(45)).toString('base64');
  const call = jest.fn(async (method: string, params: { offset?: number }) => {
    if (method === 'files.inspect') return { files: [{ path: '/tmp/shot.png', name: 'shot.png', size: 90, isDir: false }] };
    if (method === 'files.stat') return { files: [{ path: '/tmp/shot.png', mtimeMs: 1 }] };
    if (method === 'files.readBytes') {
      return params.offset === 0
        ? { data: page1, offset: 45, size: 90, eof: false }
        : { data: page2, offset: 90, size: 90, eof: true };
    }
    throw new Error(`unexpected ${method}`);
  });

  const result = await readFilePreview({ call } as never, { name: 'shot.png', path: '/tmp/shot.png' }, 'machine-a', undefined, {
    mediaStorage: storage,
  });
  expect(result.kind).toBe('image');
  if (result.kind !== 'image') throw new Error('expected image');
  expect(result.uri.startsWith(`${fakeFileSystem.roots.cache}file-previews/`)).toBe(true);
  expect(new File(result.uri).bytesSync()).toEqual(payload);
  expect(fakeFileSystem.files().filter(uri => uri.endsWith('.part'))).toEqual([]);

  result.dispose?.();
  expect(new File(result.uri).exists).toBe(false);
});

test('aborts and deletes partial files when a write fails or the request is cancelled', async () => {
  const storage = createNativePreviewMediaStorage({ availableBytes: () => 512 * 1024 * 1024 });
  const payload = pngBytes(90);
  const page1 = Buffer.from(payload.subarray(0, 45)).toString('base64');
  const controller = new AbortController();
  const call = jest.fn(async (method: string, params: { offset?: number }) => {
    if (method === 'files.inspect') return { files: [{ path: '/tmp/shot.png', name: 'shot.png', size: 90, isDir: false }] };
    if (method === 'files.stat') return { files: [{ path: '/tmp/shot.png', mtimeMs: 1 }] };
    if (method === 'files.readBytes') {
      if (params.offset === 0) return { data: page1, offset: 45, size: 90, eof: false };
      controller.abort();
      throw new Error('aborted');
    }
    throw new Error(`unexpected ${method}`);
  });

  await expect(readFilePreview({ call } as never, { name: 'shot.png', path: '/tmp/shot.png' }, 'machine-a', controller.signal, {
    mediaStorage: storage,
  })).rejects.toThrow();
  expect(fakeFileSystem.files()).toEqual([]);
});

test('refuses media downloads when free disk space is below the safety margin', () => {
  const storage = createNativePreviewMediaStorage({
    availableBytes: () => FILE_PREVIEW_MIN_FREE_DISK_BYTES - 1,
  });
  expect(() => storage.checkFreeSpace?.(1024)).toThrow('preview_free_disk_bytes=');
});

test('sweeps orphaned part files after an app kill and enforces disk budget and machine purge', () => {
  const root = new Directory(Paths.cache, 'file-previews', 'deadbeef');
  root.create({ intermediates: true, idempotent: true });
  const strayPart = new File(root, 'crashed.mp4.part');
  strayPart.create();
  strayPart.write('AAAA', { encoding: 'base64' });
  const oldA = new File(root, 'a.png');
  oldA.create();
  oldA.write(new Uint8Array(60));
  const oldB = new File(root, 'b.png');
  oldB.create();
  oldB.write(new Uint8Array(60));

  sweepPreviewMedia({ budgetBytes: 80 });
  expect(strayPart.exists).toBe(false);
  expect(oldA.exists).toBe(false);
  expect(oldB.exists).toBe(true);

  const storage = createNativePreviewMediaStorage({ availableBytes: () => 512 * 1024 * 1024 });
  const writer = storage.createTempFile({ environmentId: 'machine-z', extension: 'mp4', maxBytes: 1024 });
  writer.writeBase64('AAAA');
  const committed = writer.commit();
  expect(new File(committed).exists).toBe(true);
  purgeMachinePreviewMedia('machine-z');
  expect(new File(committed).exists).toBe(false);
});
