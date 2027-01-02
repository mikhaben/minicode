import { File } from 'expo-file-system';
import { uploadBlob, type BlobBytes } from '@minicode/core';
import type { HostDataSource } from '@minicode/host';

/** Bytes per String.fromCharCode call, below engine argument limits (native uploads policy). */
const ENCODE_SLICE = 8192;
export function base64(bytes: Uint8Array): string {
  let binary = '';
  for (let offset = 0; offset < bytes.length; offset += ENCODE_SLICE) binary += String.fromCharCode.apply(null, bytes.subarray(offset, offset + ENCODE_SLICE) as unknown as number[]);
  return btoa(binary);
}
function fileBytes(uri: string): BlobBytes & { close(): void } {
  const file = new File(uri);
  let handle: ReturnType<File['open']> | undefined;
  return {
    size: file.size,
    base64Chunk(offset, length) { handle ??= file.open(); handle.offset = offset; return base64(handle.readBytes(length)); },
    close() { handle?.close(); },
  };
}
export function nativeFileSize(uri: string): number { return new File(uri).size; }
export function requiredFileSize(uri: string, name: string, reported?: number | null): number {
  try {
    const file = reported == null ? new File(uri) : undefined;
    if (file && !file.exists) throw new Error('File unavailable');
    const size = reported ?? file?.size;
    if (size == null || !Number.isFinite(size) || size < 0) throw new Error('File size unavailable');
    return size;
  } catch { throw new Error(`Couldn't read the size of ${name}. Pick the file again.`); }
}
export type UploadFile = { uri: string; name: string; mimeType: string };
export function createUploadQueue(host: Pick<HostDataSource, 'call'>) {
  let queue = Promise.resolve(), disposed = false;
  const controllers = new Set<AbortController>();
  return {
    upload(file: UploadFile, options: { environmentId: string; signal: AbortSignal; onProgress?: (sent: number, total: number) => void }): Promise<{ blobId: string }> {
      const captured = { ...file }, environmentId = options.environmentId;
      const controller = new AbortController(), abort = () => controller.abort();
      controllers.add(controller); options.signal.addEventListener('abort', abort, { once: true });
      if (disposed || options.signal.aborted) abort();
      const result = queue.then(async () => {
        if (controller.signal.aborted) throw new Error('Upload cancelled');
        const bytes = fileBytes(captured.uri);
        try {
          const receipt = await uploadBlob(host, bytes, { name: captured.name, mimeType: captured.mimeType }, { env: environmentId, signal: controller.signal,
            onProgress: (sent, total) => { if (!controller.signal.aborted) options.onProgress?.(sent, total); } });
          if (controller.signal.aborted) throw new Error('Upload cancelled');
          return receipt;
        } finally { bytes.close(); }
      }).finally(() => { controllers.delete(controller); options.signal.removeEventListener('abort', abort); });
      queue = result.then(() => {}, () => {});
      return result;
    },
    dispose() { disposed = true; for (const controller of controllers) controller.abort(); },
  };
}
