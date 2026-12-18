import { HostError, type HostDataSource } from "@minicode/host";

/** A file's bytes as base64 pieces, read on demand so a large file never sits in memory whole. */
export type BlobBytes = {
  size: number;
  base64Chunk(offset: number, length: number): string | Promise<string>;
};

// crates/core/runtime/src/backend/blobs.rs:58-61 sets blob_chunk_bytes=512 KiB.
// A multiple of 3, so no chunk but the last ends in base64 padding.
const CHUNK_BYTES = 512 * 1024;

// The backend's attachment limits: BE d3541ca command.rs:71; runtime/backend/blobs.rs:52-55.
export const MAX_ATTACHMENTS = 20;
export const MAX_ATTACHMENT_BYTES = 20 * 1024 * 1024;

/** Bytes held as a binary string, one character per byte. */
export function binaryStringBytes(bytes: string): BlobBytes {
  return { size: bytes.length, base64Chunk: (offset, length) => btoa(bytes.slice(offset, offset + length)) };
}

/** Uploads `bytes` in 512 KiB pieces and returns the new blob's id; each acknowledgement must match what was sent. */
export async function uploadBlob(
  host: Pick<HostDataSource, "call">,
  bytes: BlobBytes,
  meta: { name: string; mimeType: string },
  opts: { env?: string; signal?: AbortSignal; onProgress?: (sent: number, total: number) => void } = {},
): Promise<{ blobId: string }> {
  const id = crypto.randomUUID();
  const { size } = bytes;
  for (let offset = 0; offset < size || offset === 0; offset += CHUNK_BYTES) {
    const length = Math.min(CHUNK_BYTES, size - offset);
    const data = await bytes.base64Chunk(offset, length);
    const saved = await host.call(
      "blobs.upload",
      { id, name: meta.name, mimeType: meta.mimeType, size, offset, data },
      { env: opts.env, signal: opts.signal },
    );
    if (saved.offset !== offset + length || saved.complete !== (saved.offset === size))
      throw new HostError(`Blob ${id} upload returned an invalid offset ${saved.offset}`, { kind: "protocol" });
    opts.onProgress?.(saved.offset, size);
    if (saved.complete) break;
  }
  return { blobId: id };
}
