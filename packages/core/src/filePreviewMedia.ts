import { HostError, type HostDataSource } from "@minicode/host";
import { attachmentExtension } from "./attachments";
import { readBlob } from "./blobs";

export type PreviewHost = Pick<HostDataSource, "call">;

export type FilePreviewProgress = {
  loaded: number;
  total?: number;
};

export type ImageDimensions = {
  width: number;
  height: number;
};

export type PreviewMediaWriter = {
  readonly uri: string;
  writeBase64(chunk: string): void;
  bytesWritten(): number;
  commit(): string;
  abort(): void;
};

export type PreviewMediaStorage = {
  createTempFile(options: { environmentId: string; extension: string; maxBytes: number; expectedBytes?: number }): PreviewMediaWriter;
  removeTempFile(uri: string): void;
  checkFreeSpace?(requiredBytes: number): void;
  sweepExpired?(): void;
};

export const FILE_PREVIEW_MAX_IMAGE_EDGE = 2048;

const FIRST_PAGE_SNIFF_BYTES = 64 * 1024;
const BASE64_PATTERN = /^[A-Za-z0-9+/]*={0,2}$/;
const BASE64_ALPHABET = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const BASE64_INDEX = new Map([...BASE64_ALPHABET].map((char, index) => [char, index]));

function startsWith(bytes: Uint8Array, magic: readonly number[]): boolean {
  if (bytes.length < magic.length) return false;
  return magic.every((byte, index) => bytes[index] === byte);
}

export function validatedBase64ByteLength(chunk: string): number {
  if (chunk.length % 4 !== 0 || !BASE64_PATTERN.test(chunk)) {
    throw new Error("Invalid base64 chunk in media stream");
  }
  const padding = chunk.endsWith("==") ? 2 : chunk.endsWith("=") ? 1 : 0;
  return (chunk.length / 4) * 3 - padding;
}

export function decodeBase64Prefix(chunk: string, maxBytes = FIRST_PAGE_SNIFF_BYTES): Uint8Array {
  const totalBytes = validatedBase64ByteLength(chunk);
  const wantBytes = Math.min(totalBytes, Math.max(0, maxBytes));
  const out = new Uint8Array(wantBytes);
  let outPos = 0;
  for (let i = 0; i < chunk.length && outPos < wantBytes; i += 4) {
    const a = BASE64_INDEX.get(chunk[i]!) ?? 0;
    const b = BASE64_INDEX.get(chunk[i + 1]!) ?? 0;
    const c = chunk[i + 2] === "=" ? 0 : (BASE64_INDEX.get(chunk[i + 2]!) ?? 0);
    const d = chunk[i + 3] === "=" ? 0 : (BASE64_INDEX.get(chunk[i + 3]!) ?? 0);
    const triple = (a << 18) | (b << 12) | (c << 6) | d;
    if (outPos < wantBytes) out[outPos++] = (triple >> 16) & 0xff;
    if (outPos < wantBytes) out[outPos++] = (triple >> 8) & 0xff;
    if (outPos < wantBytes) out[outPos++] = triple & 0xff;
  }
  return out;
}

export function sniffImageMime(bytes: Uint8Array): string | null {
  if (startsWith(bytes, [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])) return "image/png";
  if (startsWith(bytes, [0xff, 0xd8, 0xff])) return "image/jpeg";
  if (startsWith(bytes, [0x47, 0x49, 0x46, 0x38])) return "image/gif";
  if (startsWith(bytes, [0x42, 0x4d])) return "image/bmp";
  if (startsWith(bytes, [0x00, 0x00, 0x01, 0x00])) return "image/x-icon";
  if (
    bytes.length >= 12 &&
    startsWith(bytes, [0x52, 0x49, 0x46, 0x46]) &&
    startsWith(bytes.subarray(8), [0x57, 0x45, 0x42, 0x50])
  ) {
    return "image/webp";
  }
  if (bytes.length >= 12 && startsWith(bytes.subarray(4), [0x66, 0x74, 0x79, 0x70])) {
    const brand = String.fromCharCode(...bytes.subarray(8, 12));
    if (brand === "avif" || brand === "avis") return "image/avif";
    if (brand === "heic" || brand === "heix" || brand === "hevc" || brand === "hevx") return "image/heic";
    if (brand === "mif1" || brand === "msf1") return "image/heif";
  }
  return null;
}

function readU16BE(bytes: Uint8Array, offset: number): number {
  return ((bytes[offset]! << 8) | bytes[offset + 1]!) >>> 0;
}

function readU16LE(bytes: Uint8Array, offset: number): number {
  return (bytes[offset]! | (bytes[offset + 1]! << 8)) >>> 0;
}

function readU32BE(bytes: Uint8Array, offset: number): number {
  return (((bytes[offset]! << 24) | (bytes[offset + 1]! << 16) | (bytes[offset + 2]! << 8) | bytes[offset + 3]!) >>> 0);
}

function readI32LE(bytes: Uint8Array, offset: number): number {
  return (bytes[offset]! | (bytes[offset + 1]! << 8) | (bytes[offset + 2]! << 16) | (bytes[offset + 3]! << 24)) | 0;
}

export function sniffImageDimensions(bytes: Uint8Array): ImageDimensions | undefined {
  if (bytes.length >= 24 && startsWith(bytes, [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])) {
    const width = readU32BE(bytes, 16);
    const height = readU32BE(bytes, 20);
    return width > 0 && height > 0 ? { width, height } : undefined;
  }
  if (bytes.length >= 10 && startsWith(bytes, [0x47, 0x49, 0x46, 0x38])) {
    const width = readU16LE(bytes, 6);
    const height = readU16LE(bytes, 8);
    return width > 0 && height > 0 ? { width, height } : undefined;
  }
  if (bytes.length >= 26 && startsWith(bytes, [0x42, 0x4d])) {
    const width = Math.abs(readI32LE(bytes, 18));
    const height = Math.abs(readI32LE(bytes, 22));
    return width > 0 && height > 0 ? { width, height } : undefined;
  }
  if (
    bytes.length >= 30 &&
    startsWith(bytes, [0x52, 0x49, 0x46, 0x46]) &&
    startsWith(bytes.subarray(8), [0x57, 0x45, 0x42, 0x50])
  ) {
    const chunk = String.fromCharCode(...bytes.subarray(12, 16));
    if (chunk === "VP8X") {
      const width = 1 + (bytes[24]! | (bytes[25]! << 8) | (bytes[26]! << 16));
      const height = 1 + (bytes[27]! | (bytes[28]! << 8) | (bytes[29]! << 16));
      return width > 0 && height > 0 ? { width, height } : undefined;
    }
    if (chunk === "VP8 " && bytes[23] === 0x9d && bytes[24] === 0x01 && bytes[25] === 0x2a) {
      const width = readU16LE(bytes, 26) & 0x3fff;
      const height = readU16LE(bytes, 28) & 0x3fff;
      return width > 0 && height > 0 ? { width, height } : undefined;
    }
    if (chunk === "VP8L" && bytes[20] === 0x2f) {
      const bits = bytes[21]! | (bytes[22]! << 8) | (bytes[23]! << 16) | (bytes[24]! << 24);
      const width = (bits & 0x3fff) + 1;
      const height = ((bits >> 14) & 0x3fff) + 1;
      return width > 0 && height > 0 ? { width, height } : undefined;
    }
  }
  if (bytes.length >= 4 && startsWith(bytes, [0xff, 0xd8, 0xff])) {
    let offset = 2;
    while (offset + 4 < bytes.length) {
      while (offset < bytes.length && bytes[offset] === 0xff) offset++;
      if (offset >= bytes.length) break;
      const marker = bytes[offset++]!;
      if (marker === 0xd9 || marker === 0xda) break;
      if (marker === 0x01 || (marker >= 0xd0 && marker <= 0xd8)) continue;
      if (offset + 2 > bytes.length) break;
      const segmentLength = readU16BE(bytes, offset);
      if (segmentLength < 2 || offset + segmentLength > bytes.length) break;
      const isSof = (marker >= 0xc0 && marker <= 0xc3) || (marker >= 0xc5 && marker <= 0xc7) || (marker >= 0xc9 && marker <= 0xcb) || (marker >= 0xcd && marker <= 0xcf);
      if (isSof && segmentLength >= 7) {
        const height = readU16BE(bytes, offset + 3);
        const width = readU16BE(bytes, offset + 5);
        return width > 0 && height > 0 ? { width, height } : undefined;
      }
      offset += segmentLength;
    }
  }
  return undefined;
}

export function imageDisplaySize(
  natural: ImageDimensions | undefined,
  viewport: ImageDimensions,
  maxEdge = FILE_PREVIEW_MAX_IMAGE_EDGE,
): ImageDimensions {
  const safeViewportW = Math.max(1, viewport.width);
  const safeViewportH = Math.max(1, viewport.height);
  if (!natural || natural.width <= 0 || natural.height <= 0) {
    return { width: safeViewportW, height: safeViewportH };
  }
  const fitScale = Math.min(safeViewportW / natural.width, safeViewportH / natural.height, 1);
  const capScale = Math.min(maxEdge / Math.max(natural.width, natural.height), 1);
  const effectiveScale = Math.min(fitScale, capScale);
  return {
    width: Math.max(1, Math.round(natural.width * effectiveScale)),
    height: Math.max(1, Math.round(natural.height * effectiveScale)),
  };
}

export function looksLikeMarkupBytes(bytes: Uint8Array): boolean {
  let at = startsWith(bytes, [0xef, 0xbb, 0xbf]) ? 3 : 0;
  while (at < bytes.length && at < 512) {
    const code = bytes[at]!;
    if (code === 0x20 || code === 0x09 || code === 0x0a || code === 0x0d || code === 0x0c) at++;
    else break;
  }
  const end = Math.min(bytes.length, at + 16);
  let prefix = "";
  for (let i = at; i < end; i++) {
    const code = bytes[i]!;
    if (code >= 0x41 && code <= 0x5a) prefix += String.fromCharCode(code + 32);
    else if (code >= 0x20 && code <= 0x7e) prefix += String.fromCharCode(code);
    else break;
  }
  return (
    prefix.startsWith("<!doctype") ||
    prefix.startsWith("<html") ||
    prefix.startsWith("<head") ||
    prefix.startsWith("<body") ||
    prefix.startsWith("<script") ||
    prefix.startsWith("<svg") ||
    prefix.startsWith("<?xml")
  );
}

export function isPurposeUnknownError(error: unknown): boolean {
  return error instanceof HostError && error.wire?.reason === "purpose_unknown";
}

function validatePageGeometry(
  name: string,
  expectedOffset: number,
  expectedSize: number | undefined,
  page: { data: string; offset: number; size: number; eof: boolean },
): number {
  if (
    !Number.isSafeInteger(page.size) ||
    page.size < 0 ||
    !Number.isSafeInteger(page.offset) ||
    page.offset < expectedOffset ||
    page.offset > page.size ||
    (expectedSize !== undefined && page.size !== expectedSize) ||
    (!page.eof && page.offset === expectedOffset) ||
    page.eof !== (page.offset === page.size)
  ) {
    throw new Error(`${name} changed or returned an invalid page at offset ${expectedOffset}. Retry to reload.`);
  }
  const byteLength = validatedBase64ByteLength(page.data);
  const delta = page.offset - expectedOffset;
  if (byteLength !== delta || (!page.eof && byteLength % 3 !== 0)) {
    throw new Error(`${name} returned malformed page bytes at offset ${expectedOffset}.`);
  }
  return byteLength;
}

export async function readMediaToDisk(params: {
  host: PreviewHost;
  environmentId: string | undefined;
  name: string;
  mimeType: string;
  kind: "image" | "video";
  blobId?: string | null;
  path?: string | null;
  expectedSize?: number;
  maxBytes: number;
  limitName: string;
  storage: PreviewMediaStorage;
  signal?: AbortSignal;
  onProgress?: (progress: FilePreviewProgress) => void;
}): Promise<{ uri: string; size: number; mimeType: string; dimensions?: ImageDimensions; dispose: () => void }> {
  const { host, environmentId, name, kind, blobId, path, maxBytes, limitName, storage, signal, onProgress } = params;
  if (signal?.aborted) throw new Error("Preview cancelled");
  if (params.expectedSize !== undefined && params.expectedSize > maxBytes) {
    throw new Error(`This file is too large to preview. ${limitName}=${maxBytes}, asked for ${params.expectedSize}`);
  }
  if (params.expectedSize !== undefined) {
    storage.checkFreeSpace?.(params.expectedSize);
  }
  const ext = attachmentExtension(name) || (kind === "video" ? "mp4" : "bin");
  const writer = storage.createTempFile({
    environmentId: environmentId ?? "local",
    extension: ext,
    maxBytes,
    ...(params.expectedSize !== undefined ? { expectedBytes: params.expectedSize } : {}),
  });
  let committedUri: string | undefined;
  let sniffedMime = params.mimeType;
  let dimensions: ImageDimensions | undefined;
  let checkedFirstPage = false;
  let checkedSpace = params.expectedSize !== undefined;
  let totalWritten = 0;

  const inspectFirstPage = (chunk: string) => {
    if (checkedFirstPage) return;
    checkedFirstPage = true;
    const prefix = decodeBase64Prefix(chunk, FIRST_PAGE_SNIFF_BYTES);
    if (prefix.byteLength === 0) {
      throw new Error(`${name} is empty and cannot be previewed.`);
    }
    if (kind === "image") {
      const detected = sniffImageMime(prefix);
      if (!detected) {
        throw new Error(`${name} is not a supported raster image.`);
      }
      sniffedMime = detected;
      dimensions = sniffImageDimensions(prefix);
    } else if (looksLikeMarkupBytes(prefix)) {
      throw new Error(`${name} does not contain playable video data.`);
    }
  };

  try {
    let finalSize = 0;
    if (blobId) {
      const blob = await readBlob(host, {
        id: blobId,
        env: environmentId,
        signal,
        ...(params.expectedSize !== undefined ? { size: params.expectedSize } : {}),
        accept: mime => kind === "image" ? mime.startsWith("image/") : mime.startsWith("video/"),
        onPage: (chunk, offset, blobSize) => {
          if (signal?.aborted) throw new Error("Preview cancelled");
          if (blobSize > maxBytes) {
            throw new Error(`This file is too large to preview. ${limitName}=${maxBytes}, asked for ${blobSize}`);
          }
          if (!checkedSpace) {
            storage.checkFreeSpace?.(blobSize);
            checkedSpace = true;
          }
          const chunkBytes = validatedBase64ByteLength(chunk);
          if (offset === 0) inspectFirstPage(chunk);
          totalWritten += chunkBytes;
          if (totalWritten > maxBytes) {
            throw new Error(`This file is too large to preview. ${limitName}=${maxBytes}, asked for ${totalWritten}`);
          }
          writer.writeBase64(chunk);
          onProgress?.({ loaded: totalWritten, total: blobSize });
        },
      });
      if (!checkedFirstPage && blob.size === 0) {
        throw new Error(`${name} is empty and cannot be previewed.`);
      }
      if (blob.size > maxBytes) {
        throw new Error(`This file is too large to preview. ${limitName}=${maxBytes}, asked for ${blob.size}`);
      }
      if (kind === "video") sniffedMime = blob.mimeType;
      finalSize = blob.size;
      onProgress?.({ loaded: finalSize, total: finalSize });
    } else if (path) {
      let startMtime: number | null | undefined;
      try {
        const beforeStat = await host.call("files.stat", { paths: [path] }, { env: environmentId, signal });
        startMtime = beforeStat.files[0]?.mtimeMs;
      } catch {
        if (signal?.aborted) throw new Error("Preview cancelled");
        startMtime = undefined;
      }
      let offset = 0;
      let size = params.expectedSize;
      for (;;) {
        if (signal?.aborted) throw new Error("Preview cancelled");
        let page;
        try {
          page = await host.call("files.readBytes", { path, offset, purpose: "preview" }, { env: environmentId, signal });
        } catch (error) {
          if (isPurposeUnknownError(error)) {
            throw new Error("Update the daemon on this machine to preview large media files.");
          }
          throw error;
        }
        if (signal?.aborted) throw new Error("Preview cancelled");
        if (page.size > maxBytes) {
          throw new Error(`This file is too large to preview. ${limitName}=${maxBytes}, asked for ${page.size}`);
        }
        if (!checkedSpace) {
          storage.checkFreeSpace?.(page.size);
          checkedSpace = true;
        }
        const chunkBytes = validatePageGeometry(name, offset, size, page);
        size = page.size;
        if (offset === 0) inspectFirstPage(page.data);
        totalWritten += chunkBytes;
        if (totalWritten > maxBytes) {
          throw new Error(`This file is too large to preview. ${limitName}=${maxBytes}, asked for ${totalWritten}`);
        }
        if (chunkBytes > 0) {
          writer.writeBase64(page.data);
        }
        offset = page.offset;
        onProgress?.({ loaded: offset, total: size });
        if (page.eof) {
          finalSize = size;
          break;
        }
      }
      if (startMtime !== undefined && startMtime !== null) {
        let afterMtime: number | null | undefined;
        try {
          const afterStat = await host.call("files.stat", { paths: [path] }, { env: environmentId, signal });
          afterMtime = afterStat.files[0]?.mtimeMs;
        } catch {
          if (signal?.aborted) throw new Error("Preview cancelled");
          afterMtime = startMtime;
        }
        if (afterMtime !== undefined && afterMtime !== null && afterMtime !== startMtime) {
          throw new Error(`${name} changed while loading. Retry to reload the updated file.`);
        }
      }
    } else {
      throw new Error(`${name} is no longer on this machine`);
    }
    if (signal?.aborted) throw new Error("Preview cancelled");
    const written = writer.bytesWritten();
    if (written !== finalSize) {
      throw new Error(`${name} wrote ${written} of ${finalSize} bytes.`);
    }
    committedUri = writer.commit();
    const uri = committedUri;
    let disposed = false;
    const dispose = () => {
      if (disposed) return;
      disposed = true;
      storage.removeTempFile(uri);
    };
    return {
      uri,
      size: finalSize,
      mimeType: sniffedMime,
      ...(dimensions ? { dimensions } : {}),
      dispose,
    };
  } catch (error) {
    if (committedUri) storage.removeTempFile(committedUri);
    else writer.abort();
    throw error;
  }
}
