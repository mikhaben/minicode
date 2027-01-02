import { HostError, type HostDataSource } from "@minicode/host";
import { attachmentExtension } from "./attachments";
import { readBlob } from "./blobs";
import { readPagesAhead } from "./pagesAhead";

export type PreviewHost = Pick<HostDataSource, "call">;
export type FilePreviewProgress = { loaded: number; total?: number };
export type ImageDimensions = { width: number; height: number };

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

const MAX_IMAGE_EDGE = 2048;
const FIRST_PAGE_SNIFF_BYTES = 64 * 1024;
const BASE64_PATTERN = /^[A-Za-z0-9+/]*={0,2}$/;
const BASE64_INDEX = new Map([..."ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"].map((c, i) => [c, i]));

const startsWith = (bytes: Uint8Array, magic: readonly number[]) =>
  bytes.length >= magic.length && magic.every((byte, i) => bytes[i] === byte);

function validatedBase64ByteLength(chunk: string): number {
  if (chunk.length % 4 !== 0 || !BASE64_PATTERN.test(chunk)) {
    throw new Error("Invalid base64 chunk in media stream");
  }
  return base64ByteLength(chunk);
}

function base64ByteLength(chunk: string): number {
  const pad = chunk.endsWith("==") ? 2 : chunk.endsWith("=") ? 1 : 0;
  return (chunk.length / 4) * 3 - pad;
}

function decodeBase64Prefix(chunk: string, maxBytes = FIRST_PAGE_SNIFF_BYTES): Uint8Array {
  const want = Math.min(validatedBase64ByteLength(chunk), Math.max(0, maxBytes));
  const out = new Uint8Array(want);
  let p = 0;
  for (let i = 0; i < chunk.length && p < want; i += 4) {
    const t =
      ((BASE64_INDEX.get(chunk[i]!) ?? 0) << 18) |
      ((BASE64_INDEX.get(chunk[i + 1]!) ?? 0) << 12) |
      ((chunk[i + 2] === "=" ? 0 : BASE64_INDEX.get(chunk[i + 2]!) ?? 0) << 6) |
      (chunk[i + 3] === "=" ? 0 : BASE64_INDEX.get(chunk[i + 3]!) ?? 0);
    if (p < want) out[p++] = (t >> 16) & 0xff;
    if (p < want) out[p++] = (t >> 8) & 0xff;
    if (p < want) out[p++] = t & 0xff;
  }
  return out;
}

export function sniffImageMime(bytes: Uint8Array): string | null {
  if (startsWith(bytes, [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])) return "image/png";
  if (startsWith(bytes, [0xff, 0xd8, 0xff])) return "image/jpeg";
  if (startsWith(bytes, [0x47, 0x49, 0x46, 0x38])) return "image/gif";
  if (startsWith(bytes, [0x42, 0x4d])) return "image/bmp";
  if (startsWith(bytes, [0x00, 0x00, 0x01, 0x00])) return "image/x-icon";
  if (bytes.length >= 12 && startsWith(bytes, [0x52, 0x49, 0x46, 0x46]) && startsWith(bytes.subarray(8), [0x57, 0x45, 0x42, 0x50])) {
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

const u16be = (b: Uint8Array, o: number) => ((b[o]! << 8) | b[o + 1]!) >>> 0;
const u16le = (b: Uint8Array, o: number) => (b[o]! | (b[o + 1]! << 8)) >>> 0;
const u32be = (b: Uint8Array, o: number) => (((b[o]! << 24) | (b[o + 1]! << 16) | (b[o + 2]! << 8) | b[o + 3]!) >>> 0);

export function sniffImageDimensions(bytes: Uint8Array): ImageDimensions | undefined {
  if (bytes.length >= 24 && startsWith(bytes, [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])) {
    const width = u32be(bytes, 16), height = u32be(bytes, 20);
    return width > 0 && height > 0 ? { width, height } : undefined;
  }
  if (bytes.length >= 10 && startsWith(bytes, [0x47, 0x49, 0x46, 0x38])) {
    const width = u16le(bytes, 6), height = u16le(bytes, 8);
    return width > 0 && height > 0 ? { width, height } : undefined;
  }
  if (bytes.length >= 26 && startsWith(bytes, [0x42, 0x4d])) {
    const width = Math.abs((bytes[18]! | (bytes[19]! << 8) | (bytes[20]! << 16) | (bytes[21]! << 24)) | 0);
    const height = Math.abs((bytes[22]! | (bytes[23]! << 8) | (bytes[24]! << 16) | (bytes[25]! << 24)) | 0);
    return width > 0 && height > 0 ? { width, height } : undefined;
  }
  if (bytes.length >= 30 && startsWith(bytes, [0x52, 0x49, 0x46, 0x46]) && startsWith(bytes.subarray(8), [0x57, 0x45, 0x42, 0x50])) {
    const chunk = String.fromCharCode(...bytes.subarray(12, 16));
    if (chunk === "VP8X") return { width: 1 + (bytes[24]! | (bytes[25]! << 8) | (bytes[26]! << 16)), height: 1 + (bytes[27]! | (bytes[28]! << 8) | (bytes[29]! << 16)) };
    if (chunk === "VP8 " && bytes[23] === 0x9d && bytes[24] === 0x01 && bytes[25] === 0x2a) return { width: u16le(bytes, 26) & 0x3fff, height: u16le(bytes, 28) & 0x3fff };
    if (chunk === "VP8L" && bytes[20] === 0x2f) {
      const bits = bytes[21]! | (bytes[22]! << 8) | (bytes[23]! << 16) | (bytes[24]! << 24);
      return { width: (bits & 0x3fff) + 1, height: ((bits >> 14) & 0x3fff) + 1 };
    }
  }
  if (bytes.length >= 4 && startsWith(bytes, [0xff, 0xd8, 0xff])) {
    for (let o = 2; o + 4 < bytes.length;) {
      while (o < bytes.length && bytes[o] === 0xff) o++;
      if (o >= bytes.length) break;
      const m = bytes[o++]!;
      if (m === 0xd9 || m === 0xda) break;
      if (m === 0x01 || (m >= 0xd0 && m <= 0xd8)) continue;
      if (o + 2 > bytes.length) break;
      const len = u16be(bytes, o);
      if (len < 2 || o + len > bytes.length) break;
      if (len >= 7 && ((m >= 0xc0 && m <= 0xc3) || (m >= 0xc5 && m <= 0xc7) || (m >= 0xc9 && m <= 0xcb) || (m >= 0xcd && m <= 0xcf))) {
        const height = u16be(bytes, o + 3), width = u16be(bytes, o + 5);
        return width > 0 && height > 0 ? { width, height } : undefined;
      }
      o += len;
    }
  }
  return undefined;
}

export function imageDisplaySize(
  natural: ImageDimensions | undefined,
  viewport: ImageDimensions,
  maxEdge = MAX_IMAGE_EDGE,
): ImageDimensions {
  const vw = Math.max(1, viewport.width), vh = Math.max(1, viewport.height);
  if (!natural || natural.width <= 0 || natural.height <= 0) return { width: vw, height: vh };
  const scale = Math.min(vw / natural.width, vh / natural.height, maxEdge / Math.max(natural.width, natural.height), 1);
  return { width: Math.max(1, Math.round(natural.width * scale)), height: Math.max(1, Math.round(natural.height * scale)) };
}

const IMAGE_FTYP_BRANDS = new Set(["avif", "avis", "heic", "heix", "hevc", "hevx", "mif1", "msf1"]);
const QT_TOP_BOXES = new Set(["moov", "wide", "free", "mdat", "skip", "pnot"]);

function hasFourCc(bytes: Uint8Array, code: readonly [number, number, number, number]): boolean {
  for (let i = 0; i + 4 <= bytes.length; i++) {
    if (bytes[i] === code[0] && bytes[i + 1] === code[1] && bytes[i + 2] === code[2] && bytes[i + 3] === code[3]) return true;
  }
  return false;
}

export function sniffVideoMime(bytes: Uint8Array): string | null {
  if (bytes.length < 12) return null;
  if (hasFourCc(bytes, [0x72, 0x6d, 0x72, 0x61]) || hasFourCc(bytes, [0x72, 0x64, 0x72, 0x66])) return null;
  const box = String.fromCharCode(bytes[4]!, bytes[5]!, bytes[6]!, bytes[7]!);
  if (box === "ftyp") {
    const brand = String.fromCharCode(bytes[8]!, bytes[9]!, bytes[10]!, bytes[11]!);
    if (IMAGE_FTYP_BRANDS.has(brand)) return null;
    if (brand === "qt  ") return "video/quicktime";
    if (brand.startsWith("3gp")) return "video/3gpp";
    if (brand.startsWith("3g2")) return "video/3gpp2";
    return "video/mp4";
  }
  if (QT_TOP_BOXES.has(box) && u32be(bytes, 0) >= 8) return "video/quicktime";
  if (startsWith(bytes, [0x1a, 0x45, 0xdf, 0xa3])) {
    const head = String.fromCharCode(...bytes.subarray(0, Math.min(bytes.length, 64))).toLowerCase();
    return head.includes("webm") ? "video/webm" : "video/x-matroska";
  }
  if (startsWith(bytes, [0x4f, 0x67, 0x67, 0x53])) return "video/ogg";
  if (startsWith(bytes, [0x52, 0x49, 0x46, 0x46]) && startsWith(bytes.subarray(8), [0x41, 0x56, 0x49, 0x20])) {
    return "video/x-msvideo";
  }
  if (startsWith(bytes, [0x00, 0x00, 0x01, 0xba]) || startsWith(bytes, [0x00, 0x00, 0x01, 0xb3])) return "video/mpeg";
  if (bytes.length >= 377 && bytes[0] === 0x47 && bytes[188] === 0x47 && bytes[376] === 0x47) return "video/mpeg";
  return null;
}

function validatePage(name: string, offset: number, expectedSize: number | undefined, page: { data: string; offset: number; size: number; eof: boolean }): number {
  if (
    !Number.isSafeInteger(page.size) || page.size < 0 ||
    !Number.isSafeInteger(page.offset) || page.offset < offset || page.offset > page.size ||
    (expectedSize !== undefined && page.size !== expectedSize) ||
    (!page.eof && page.offset === offset) || page.eof !== (page.offset === page.size)
  ) {
    throw new Error(`${name} changed or returned an invalid page at offset ${offset}. Retry to reload.`);
  }
  const bytes = validatedBase64ByteLength(page.data);
  if (bytes !== page.offset - offset || (!page.eof && bytes % 3 !== 0)) {
    throw new Error(`${name} returned malformed page bytes at offset ${offset}.`);
  }
  return bytes;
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
  useMediaPurpose?: boolean;
  storage: PreviewMediaStorage;
  signal?: AbortSignal;
  onProgress?: (progress: FilePreviewProgress) => void;
}): Promise<{ uri: string; size: number; mimeType: string; dimensions?: ImageDimensions; dispose: () => void }> {
  const { host, environmentId, name, kind, blobId, path, maxBytes, limitName, storage, signal, onProgress } = params;
  const checkCancelled = () => { if (signal?.aborted) throw new Error("Preview cancelled"); };
  const checkCap = (actual: number) => {
    if (actual > maxBytes) throw new Error(`This file is too large to preview. ${limitName}=${maxBytes}, asked for ${actual}`);
  };
  checkCancelled();
  if (params.expectedSize !== undefined) {
    checkCap(params.expectedSize);
    storage.checkFreeSpace?.(params.expectedSize);
  }
  const writer = storage.createTempFile({
    environmentId: environmentId ?? "local",
    extension: attachmentExtension(name) || (kind === "video" ? "mp4" : "bin"),
    maxBytes,
    ...(params.expectedSize !== undefined ? { expectedBytes: params.expectedSize } : {}),
  });
  let committedUri: string | undefined;
  let sniffedMime = params.mimeType;
  let dimensions: ImageDimensions | undefined;
  let checkedFirst = false;
  let checkedSpace = params.expectedSize !== undefined;
  let totalWritten = 0;

  const inspectFirst = (chunk: string) => {
    if (checkedFirst) return;
    checkedFirst = true;
    const prefix = decodeBase64Prefix(chunk, FIRST_PAGE_SNIFF_BYTES);
    if (!prefix.byteLength) throw new Error(`${name} is empty and cannot be previewed.`);
    if (kind === "image") {
      const detected = sniffImageMime(prefix);
      if (!detected) throw new Error(`${name} is not a supported raster image.`);
      sniffedMime = detected;
      dimensions = sniffImageDimensions(prefix);
    } else {
      const detected = sniffVideoMime(prefix);
      if (!detected) throw new Error(`${name} does not contain playable video data.`);
      sniffedMime = detected;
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
        accept: mime => mime.startsWith(kind === "image" ? "image/" : "video/"),
        onPage: (chunk, offset, blobSize) => {
          checkCancelled();
          checkCap(blobSize);
          if (!checkedSpace) { storage.checkFreeSpace?.(blobSize); checkedSpace = true; }
          const chunkBytes = base64ByteLength(chunk);
          if (offset === 0) inspectFirst(chunk);
          totalWritten += chunkBytes;
          checkCap(totalWritten);
          writer.writeBase64(chunk);
          onProgress?.({ loaded: totalWritten, total: blobSize });
        },
      });
      if (!checkedFirst && blob.size === 0) throw new Error(`${name} is empty and cannot be previewed.`);
      checkCap(blob.size);
      if (kind === "video") sniffedMime = blob.mimeType;
      finalSize = blob.size;
      onProgress?.({ loaded: finalSize, total: finalSize });
    } else if (path) {
      const statMtime = async () => {
        try { return (await host.call("files.stat", { paths: [path] }, { env: environmentId, signal })).files[0]?.mtimeMs; }
        catch { checkCancelled(); return undefined; }
      };
      const startMtime = await statMtime();
      let size = params.expectedSize;
      const purpose = params.useMediaPurpose ? "media" : "preview";
      const last = await readPagesAhead(async (at, pages) => {
        try {
          return await host.call("files.readBytes", { path, offset: at, purpose }, { env: environmentId, signal: pages });
        } catch (error) {
          if (error instanceof HostError && error.wire?.reason === "purpose_unknown") {
            throw new Error("Update the daemon on this machine to preview large media files.");
          }
          throw error;
        }
      }, (page, offset) => {
        checkCancelled();
        checkCap(page.size);
        if (!checkedSpace) { storage.checkFreeSpace?.(page.size); checkedSpace = true; }
        const chunkBytes = validatePage(name, offset, size, page);
        size = page.size;
        if (offset === 0) inspectFirst(page.data);
        totalWritten += chunkBytes;
        checkCap(totalWritten);
        if (chunkBytes > 0) writer.writeBase64(page.data);
        onProgress?.({ loaded: page.offset, total: page.size });
      }, { size: params.expectedSize, signal });
      finalSize = last.size;
      if (startMtime != null) {
        const afterMtime = await statMtime();
        if (afterMtime != null && afterMtime !== startMtime) {
          throw new Error(`${name} changed while loading. Retry to reload the updated file.`);
        }
      }
    } else {
      throw new Error(`${name} is no longer on this machine`);
    }
    checkCancelled();
    const written = writer.bytesWritten();
    if (written !== finalSize) throw new Error(`${name} wrote ${written} of ${finalSize} bytes.`);
    committedUri = writer.commit();
    const uri = committedUri;
    let disposed = false;
    return {
      uri,
      size: finalSize,
      mimeType: sniffedMime,
      ...(dimensions ? { dimensions } : {}),
      dispose() { if (!disposed) { disposed = true; storage.removeTempFile(uri); } },
    };
  } catch (error) {
    if (committedUri) storage.removeTempFile(committedUri);
    else writer.abort();
    throw error;
  }
}
