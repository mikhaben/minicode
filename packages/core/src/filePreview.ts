import { HostError } from "@minicode/host";
import { attachmentExtension, attachmentMime } from "./attachments";
import { readBlob } from "./blobs";
import {
  readMediaToDisk,
  type FilePreviewProgress,
  type ImageDimensions,
  type PreviewHost,
  type PreviewMediaStorage,
} from "./filePreviewMedia";
import { joinPath, resolveWorkspaceFileReference } from "./paths";

export type FilePreviewLocation = { line: number; column?: number };

export type FilePreviewFile = {
  name: string;
  mimeType?: string;
  size?: number;
  blobId?: string | null;
  path?: string | null;
  line?: number;
  column?: number;
};

export type FilePreviewKind = "image" | "video" | "markdown" | "svg" | "html" | "text" | "unsupported";
export type SwitchablePreviewFormat = "markdown" | "svg" | "html";
export type FilePreviewViewMode = "preview" | "source";

export type FilePreview =
  | { kind: "image"; uri: string; mimeType?: string; size?: number; dimensions?: ImageDimensions; dispose?: () => void }
  | { kind: "image-confirm"; mimeType: string; size: number }
  | { kind: "video"; uri: string; mimeType: string; size: number; dispose?: () => void }
  | { kind: "video-confirm"; mimeType: string; size?: number }
  | { kind: "markdown" | "svg" | "html" | "text"; text: string }
  | { kind: "binary" | "non-utf8"; size: number }
  | { kind: "unsupported"; label: string; size?: number };

export type ReadFilePreviewOptions = {
  mediaStorage?: PreviewMediaStorage;
  allowLargeMedia?: boolean;
  videoPlaybackSupported?: boolean;
  onProgress?: (progress: FilePreviewProgress) => void;
};

export const FILE_PREVIEW_IMAGE_BYTES = 20 * 1024 * 1024;
export const FILE_PREVIEW_AUTO_LOAD_IMAGE_BYTES = 8 * 1024 * 1024;
export const FILE_PREVIEW_TEXT_BYTES = 8 * 1024 * 1024;
export const FILE_PREVIEW_VIDEO_BYTES = 25 * 1024 * 1024;
export const FILE_PREVIEW_MEDIA_BYTES = 256 * 1024 * 1024;

const IMAGE_TYPES = new Set([
  "image/png", "image/jpeg", "image/gif", "image/webp", "image/heic", "image/heif", "image/avif", "image/bmp", "image/x-icon",
]);

const VIDEO_MIME_BY_EXT: Readonly<Record<string, string>> = {
  mp4: "video/mp4", m4v: "video/mp4", mov: "video/quicktime", webm: "video/webm", ogv: "video/ogg",
  avi: "video/x-msvideo", mkv: "video/x-matroska", mpg: "video/mpeg", mpeg: "video/mpeg", "3gp": "video/3gpp", "3g2": "video/3gpp2",
};

const UNSUPPORTED_GROUPS: readonly [string, string][] = [
  ["Disk image", "dmg iso img"],
  ["Installer package", "pkg msi"],
  ["Executable", "exe"],
  ["Application", "app"],
  ["Android package", "apk"],
  ["iOS app archive", "ipa"],
  ["Package archive", "deb rpm"],
  ["Archive", "zip tar gz tgz bz2 xz rar 7z"],
  ["PDF document", "pdf"],
  ["Word document", "doc docx"],
  ["Spreadsheet", "xls xlsx"],
  ["Presentation", "ppt pptx"],
  ["Audio file", "mp3 wav m4a aac ogg flac"],
  ["WebAssembly binary", "wasm"],
  ["SQLite database", "sqlite sqlite3"],
  ["Database file", "db"],
  ["Binary library", "dylib so dll"],
];
const UNSUPPORTED_BY_EXT = new Map<string, string>(
  UNSUPPORTED_GROUPS.flatMap(([label, exts]) => exts.split(" ").map((ext): [string, string] => [ext, label])),
);

const DEFAULT_VIEW_MODE: Readonly<Record<SwitchablePreviewFormat, FilePreviewViewMode>> = {
  markdown: "preview",
  html: "preview",
  svg: "source",
};
const sessionViewModes = new Map<SwitchablePreviewFormat, FilePreviewViewMode>();

export function isSvgFile(name: string, mimeType?: string | null): boolean {
  return /\.svg$/i.test(name) || attachmentMime(name, mimeType) === "image/svg+xml";
}

function videoMimeForPath(name: string, mimeType?: string | null): string | null {
  const fromExt = VIDEO_MIME_BY_EXT[attachmentExtension(name)];
  if (fromExt) return fromExt;
  return mimeType?.toLowerCase().startsWith("video/") ? mimeType.toLowerCase() : null;
}

function unsupportedFileLabel(name: string, mimeType?: string | null): string | undefined {
  const fromExt = UNSUPPORTED_BY_EXT.get(attachmentExtension(name));
  if (fromExt) return fromExt;
  const norm = mimeType?.toLowerCase();
  if (norm === "application/pdf") return "PDF document";
  if (norm === "application/zip" || norm === "application/gzip" || norm === "application/x-tar") return "Archive";
  return norm?.startsWith("audio/") ? "Audio file" : undefined;
}

export function filePreviewKind(name: string, mimeType?: string | null): FilePreviewKind {
  const mime = attachmentMime(name, mimeType);
  if (isSvgFile(name, mime)) return "svg";
  if (/\.(html|htm)$/i.test(name) || mime === "text/html") return "html";
  if (/\.(md|markdown|mdx)$/i.test(name) || mime === "text/markdown") return "markdown";
  if (videoMimeForPath(name, mime)) return "video";
  if (IMAGE_TYPES.has(mime)) return "image";
  if (unsupportedFileLabel(name, mime)) return "unsupported";
  return "text";
}

export function switchablePreviewFormat(kind: FilePreviewKind): SwitchablePreviewFormat | undefined {
  return kind === "markdown" || kind === "svg" || kind === "html" ? kind : undefined;
}

export function initialFilePreviewMode(format: SwitchablePreviewFormat, options?: { line?: number }): FilePreviewViewMode {
  if (options?.line !== undefined && Number.isSafeInteger(options.line) && options.line > 0) return "source";
  return sessionViewModes.get(format) ?? DEFAULT_VIEW_MODE[format];
}

export function rememberFilePreviewMode(format: SwitchablePreviewFormat, mode: FilePreviewViewMode): void {
  sessionViewModes.set(format, mode);
}

export function resetFilePreviewSessionModes(): void {
  sessionViewModes.clear();
}

export function parseFileReferenceLocation(reference: string): { path: string; location?: FilePreviewLocation } {
  const trimmed = reference.trim();
  const match = trimmed.match(/(?::(\d+)(?::(\d+))?|#L(\d+)(?:-L\d+)?)$/);
  if (!match) return { path: trimmed };
  const line = Number(match[1] ?? match[3]);
  const column = match[2] ? Number(match[2]) : undefined;
  const location = Number.isSafeInteger(line) && line > 0
    ? { line, ...(column && Number.isSafeInteger(column) && column > 0 ? { column } : {}) }
    : undefined;
  return { path: trimmed.slice(0, match.index), ...(location ? { location } : {}) };
}

export function resolveFilePreviewLink(href: string, cwd?: string): { path: string; navigation?: FilePreviewLocation } | undefined {
  const trimmed = href.trim();
  if (/^file:\/\//i.test(trimmed)) {
    const rest = trimmed.slice("file://".length);
    if (!rest.startsWith("/") && !rest.toLowerCase().startsWith("localhost/")) return undefined;
  }
  const resolved = resolveWorkspaceFileReference(trimmed, cwd);
  if (resolved) return resolved;
  if (!trimmed.startsWith("~/")) return undefined;
  const parsed = parseFileReferenceLocation(trimmed);
  let path = parsed.path;
  try { path = decodeURIComponent(path); } catch {}
  path = path.replace(/\\ /g, " ");
  if (!path.startsWith("~/") || path.includes("://") || path.includes("\0")) return undefined;
  return { path, ...(parsed.location ? { navigation: parsed.location } : {}) };
}

export function fileFromReference(reference: string, cwd: string, explicitLocation?: FilePreviewLocation): FilePreviewFile {
  const parsed = parseFileReferenceLocation(reference);
  let value = parsed.path;
  const location = explicitLocation ?? parsed.location;
  const isFileUrl = /^file:\/\//i.test(value);
  if (isFileUrl) {
    value = value.slice("file://".length);
    if (value.toLowerCase().startsWith("localhost/")) value = value.slice("localhost".length);
  }
  if (isFileUrl || /%[0-9a-fA-F]{2}/.test(value)) {
    try { value = decodeURIComponent(value); } catch {}
  }
  value = value.replace(/\\ /g, " ");
  const path = value.startsWith("/") || value.startsWith("~") || value.startsWith("remote://")
    ? value
    : cwd ? joinPath(cwd, value) : value;
  const name = path.replace(/\/+$/, "").split("/").pop() || path;
  return {
    name,
    path,
    ...(location ? { line: location.line, ...(location.column ? { column: location.column } : {}) } : {}),
  };
}

const SEXTETS = new Map([..."ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"].map((c, i) => [c, i]));

export function textOfBase64(pages: readonly string[]): string {
  return decodedText(pages).text;
}

function decodedText(pages: readonly string[]): { text: string; kind?: "binary" | "non-utf8" } {
  const units: number[] = [];
  let output = "", need = 0, point = 0, minimum = 0, nul = false, invalid = false;
  const flush = () => { output += String.fromCharCode(...units); units.length = 0; };
  const put = (code: number) => {
    if (code > 0xffff) { const v = code - 0x10000; units.push(0xd800 + (v >> 10), 0xdc00 + (v & 0x3ff)); } else units.push(code);
    if (units.length > 4096) flush();
  };
  const replacement = () => { invalid = true; put(0xfffd); };
  const byte = (value: number) => {
    nul ||= value === 0;
    if (need > 0) {
      if ((value & 0xc0) === 0x80) {
        point = (point << 6) | (value & 0x3f);
        if (--need === 0) {
          if (point < minimum || point > 0x10ffff || (point >= 0xd800 && point <= 0xdfff)) replacement();
          else put(point);
        }
        return;
      }
      need = 0; replacement();
    }
    if (value < 0x80) put(value);
    else if (value >= 0xc2 && value < 0xe0) { point = value & 0x1f; need = 1; minimum = 0x80; }
    else if (value >= 0xe0 && value < 0xf0) { point = value & 0x0f; need = 2; minimum = 0x800; }
    else if (value >= 0xf0 && value < 0xf5) { point = value & 0x07; need = 3; minimum = 0x10000; }
    else replacement();
  };
  for (const page of pages) {
    let bits = 0, count = 0;
    for (const char of page) {
      const sextet = SEXTETS.get(char);
      if (sextet === undefined) continue;
      bits = (bits << 6) | sextet; count += 6;
      if (count >= 8) { count -= 8; byte((bits >> count) & 0xff); bits &= (1 << count) - 1; }
    }
  }
  if (need > 0) replacement();
  flush();
  return { text: output, kind: nul ? "binary" : invalid ? "non-utf8" : undefined };
}

function checkSize(name: string, max: number, actual: number | undefined) {
  if (actual !== undefined && actual > max) {
    throw new Error(`This file is too large to preview. ${name}=${max}, asked for ${actual}`);
  }
}

async function inspectPath(host: PreviewHost, path: string, env: string | undefined, signal: AbortSignal | undefined) {
  return (await host.call("files.inspect", { paths: [path] }, { env, signal })).files[0];
}

function memoryDataUriStorage(): PreviewMediaStorage {
  return {
    createTempFile() {
      const chunks: string[] = [];
      let bytes = 0;
      return {
        uri: "",
        writeBase64(chunk) {
          const pad = chunk.endsWith("==") ? 2 : chunk.endsWith("=") ? 1 : 0;
          bytes += (chunk.length / 4) * 3 - pad;
          chunks.push(chunk);
        },
        bytesWritten: () => bytes,
        commit: () => chunks.join(""),
        abort() { chunks.length = 0; },
      };
    },
    removeTempFile() {},
  };
}

export async function readFilePreview(
  host: PreviewHost,
  file: FilePreviewFile,
  env: string | undefined,
  signal?: AbortSignal,
  options?: ReadFilePreviewOptions,
): Promise<FilePreview> {
  const kind = filePreviewKind(file.name, file.mimeType);
  if (!file.blobId && !file.path) throw new Error(`${file.name} is no longer on this machine`);

  if (kind === "unsupported") {
    const label = unsupportedFileLabel(file.name, file.mimeType) ?? "Unsupported file";
    if (file.blobId) return { kind: "unsupported", label, ...(file.size !== undefined ? { size: file.size } : {}) };
    try {
      const found = await inspectPath(host, file.path!, env, signal);
      if (found) return { kind: "unsupported", label, size: found.size };
      if (file.size !== undefined) return { kind: "unsupported", label, size: file.size };
      throw new Error(`${file.name} was not found on this machine`);
    } catch (error) {
      if (signal?.aborted || file.size === undefined) throw error;
      return { kind: "unsupported", label, size: file.size };
    }
  }

  if (kind === "video") {
    const mimeType = videoMimeForPath(file.name, file.mimeType) ?? "video/mp4";
    const isBlob = !!file.blobId;
    const maxBytes = isBlob ? FILE_PREVIEW_IMAGE_BYTES : FILE_PREVIEW_MEDIA_BYTES;
    const limitName = isBlob ? "file_preview_blob_bytes" : "file_preview_media_bytes";
    let size = file.size;
    if (size === undefined && file.path && !isBlob) {
      const found = await inspectPath(host, file.path, env, signal);
      if (!found) throw new Error(`${file.name} was not found on this machine`);
      if (found.isDir) throw new Error(`${file.name} is a folder, not a video file`);
      size = found.size;
    }
    if (options?.videoPlaybackSupported === false) {
      return { kind: "video-confirm", mimeType, ...(size !== undefined ? { size } : {}) };
    }
    checkSize(limitName, maxBytes, size);
    if (!options?.allowLargeMedia) return { kind: "video-confirm", mimeType, ...(size !== undefined ? { size } : {}) };
    if (!options.mediaStorage) throw new Error("Video preview requires temporary disk storage.");
    const useMediaPurpose = !isBlob && size !== undefined && size > FILE_PREVIEW_VIDEO_BYTES;
    const media = await readMediaToDisk({
      host, environmentId: env, name: file.name, mimeType, kind: "video",
      blobId: file.blobId, path: file.path, expectedSize: size, maxBytes, limitName,
      useMediaPurpose, storage: options.mediaStorage, signal, onProgress: options.onProgress,
    });
    return { kind: "video", uri: media.uri, mimeType: media.mimeType, size: media.size, dispose: media.dispose };
  }

  if (kind === "image") {
    const mimeType = attachmentMime(file.name, file.mimeType);
    const isBlob = !!file.blobId;
    const canStreamLargePath = !isBlob && !!options?.mediaStorage;
    const maxBytes = canStreamLargePath ? FILE_PREVIEW_MEDIA_BYTES : FILE_PREVIEW_IMAGE_BYTES;
    const limitName = canStreamLargePath ? "file_preview_media_bytes" : "file_preview_image_bytes";
    let size = file.size;
    if (size === undefined && file.path && !isBlob) {
      try { size = (await inspectPath(host, file.path, env, signal))?.size; }
      catch (error) { if (signal?.aborted) throw error; }
    }
    checkSize(limitName, maxBytes, size);
    if (size !== undefined && size > FILE_PREVIEW_AUTO_LOAD_IMAGE_BYTES && !options?.allowLargeMedia) {
      return { kind: "image-confirm", mimeType, size };
    }
    if (!options?.mediaStorage && size !== undefined && size > FILE_PREVIEW_AUTO_LOAD_IMAGE_BYTES) {
      throw new Error("Large image preview requires temporary disk storage.");
    }
    const transferCap = options?.mediaStorage
      ? (options.allowLargeMedia ? maxBytes : FILE_PREVIEW_AUTO_LOAD_IMAGE_BYTES)
      : FILE_PREVIEW_AUTO_LOAD_IMAGE_BYTES;
    const useMediaPurpose = canStreamLargePath && !!options?.allowLargeMedia && size !== undefined && size > FILE_PREVIEW_VIDEO_BYTES;
    const media = await readMediaToDisk({
      host, environmentId: env, name: file.name, mimeType, kind: "image",
      blobId: file.blobId, path: file.path, expectedSize: size, maxBytes: transferCap, limitName,
      useMediaPurpose, storage: options?.mediaStorage ?? memoryDataUriStorage(), signal, onProgress: options?.onProgress,
    });
    return {
      kind: "image",
      uri: options?.mediaStorage ? media.uri : `data:${media.mimeType};base64,${media.uri}`,
      mimeType: media.mimeType,
      size: media.size,
      ...(media.dimensions ? { dimensions: media.dimensions } : {}),
      ...(options?.mediaStorage ? { dispose: media.dispose } : {}),
    };
  }

  checkSize("file_preview_text_bytes", FILE_PREVIEW_TEXT_BYTES, file.size);
  if (file.blobId) {
    const blob = await readBlob(host, { id: file.blobId, env, signal });
    checkSize("file_preview_text_bytes", FILE_PREVIEW_TEXT_BYTES, blob.size);
    const decoded = decodedText(blob.chunks);
    return decoded.kind ? { kind: decoded.kind, size: blob.size } : { kind, text: decoded.text };
  }
  try {
    return { kind, text: (await host.call("files.readText", { path: file.path! }, { env, signal })).content };
  } catch (error) {
    if (!(error instanceof HostError) || !["binary_file", "not_utf8"].includes(error.wire?.reason ?? "")) throw error;
    let found;
    try {
      found = await inspectPath(host, file.path!, env, signal);
    } catch (inspection) {
      throw new Error(`${error.message}. Couldn’t read file size: ${inspection instanceof Error ? inspection.message : String(inspection)}`);
    }
    if (!found) throw new Error(`${error.message}. File size is unavailable.`);
    return { kind: error.wire?.reason === "binary_file" ? "binary" : "non-utf8", size: found.size };
  }
}
