import type { AttachmentOrigin, DeviceKind } from "@minicode/protocol";
import { MAX_ATTACHMENT_BYTES, MAX_ATTACHMENTS } from "./uploads";

export function originMark(origin: AttachmentOrigin | null | undefined, viewer: DeviceKind): "computer" | "phone" | undefined {
  const source = origin?.kind === "desktop" || origin?.kind === "web" ? "computer" : origin?.kind === "mobile" ? "phone" : undefined;
  const target = viewer === "desktop" || viewer === "web" ? "computer" : viewer === "mobile" ? "phone" : undefined;
  return source && target && source !== target ? source : undefined;
}

/** What a client shows and sends for a file: an image or audio clip the harness can read, else a file. */
export type AttachmentKind = "image" | "audio" | "file";

/** A copied folder. No harness can open one, so it travels as its path. */
export const FOLDER_MIME = "inode/directory";

/** MIME types providers typically send as vision input. */
const VISION_MIME = new Set(["image/png", "image/jpeg", "image/jpg", "image/gif", "image/webp"]);

/** System litter a folder drop or a paste carries along. */
const SKIP_NAMES = new Set([".ds_store", "thumbs.db", "desktop.ini"]);

const MIME_BY_EXT: Record<string, string> = {
  png: "image/png",
  jpg: "image/jpeg",
  jpeg: "image/jpeg",
  gif: "image/gif",
  webp: "image/webp",
  bmp: "image/bmp",
  ico: "image/x-icon",
  svg: "image/svg+xml",
  tif: "image/tiff",
  tiff: "image/tiff",
  heic: "image/heic",
  heif: "image/heif",
  avif: "image/avif",
  mp3: "audio/mpeg",
  wav: "audio/wav",
  m4a: "audio/mp4",
  aac: "audio/aac",
  ogg: "audio/ogg",
  flac: "audio/flac",
  mp4: "video/mp4",
  mov: "video/quicktime",
  webm: "video/webm",
  mkv: "video/x-matroska",
  pdf: "application/pdf",
  txt: "text/plain",
  md: "text/markdown",
  markdown: "text/markdown",
  csv: "text/csv",
  tsv: "text/tab-separated-values",
  html: "text/html",
  htm: "text/html",
  xml: "application/xml",
  json: "application/json",
  yaml: "text/yaml",
  yml: "text/yaml",
  toml: "application/toml",
  rtf: "application/rtf",
  doc: "application/msword",
  docx: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
  xls: "application/vnd.ms-excel",
  xlsx: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
  ppt: "application/vnd.ms-powerpoint",
  pptx: "application/vnd.openxmlformats-officedocument.presentationml.presentation",
  zip: "application/zip",
  gz: "application/gzip",
  tar: "application/x-tar",
  ts: "text/plain",
  tsx: "text/plain",
  js: "text/javascript",
  jsx: "text/plain",
  mjs: "text/javascript",
  cjs: "text/javascript",
  css: "text/css",
  rs: "text/plain",
  py: "text/x-python",
  go: "text/plain",
  java: "text/plain",
  kt: "text/plain",
  swift: "text/plain",
  c: "text/plain",
  h: "text/plain",
  cc: "text/plain",
  cpp: "text/plain",
  hpp: "text/plain",
  cs: "text/plain",
  rb: "text/plain",
  php: "text/plain",
  sh: "text/plain",
  zsh: "text/plain",
  bash: "text/plain",
  sql: "application/sql",
  graphql: "application/graphql",
};

const TEXT_EXTS = new Set([
  "txt", "md", "rst", "log", "cfg", "ini", "env", "lock", "gradle", "cmake", "mk", "vue", "svelte", "astro", "scss",
  "sass", "less", "lua", "r", "jl", "ex", "exs", "erl", "hs", "ml", "clj", "scala", "groovy", "dart", "nim", "zig",
  "proto", "graphqls",
]);

function basename(path: string): string {
  const trimmed = path.replace(/\/+$/, "") || "/";
  const parts = trimmed.split("/").filter(Boolean);
  return parts[parts.length - 1] ?? trimmed;
}

export function isVisionImage(mimeType: string): boolean {
  return VISION_MIME.has(mimeType.toLowerCase());
}

export function normalizeImageMime(mimeType: string): string {
  const mime = mimeType.toLowerCase();
  if (mime === "image/jpg") return "image/jpeg";
  return mime;
}

export function isAttachmentFolder(file: { mimeType: string }): boolean {
  return file.mimeType === FOLDER_MIME;
}

/** Require a deliverable source instead of silently dropping an attachment. */
export function attachmentPath(file: { name: string; path?: string }): string {
  if (!file.path?.trim()) {
    throw new Error(`Cannot attach ${JSON.stringify(file.name)}: no local file path is available. Attach the file again.`);
  }
  return file.path;
}

/** The lower-case extension of a file name, or "" for none (a leading dot is part of the name). */
export function attachmentExtension(name: string): string {
  const base = basename(name).toLowerCase();
  const dot = base.lastIndexOf(".");
  if (dot <= 0 || dot === base.length - 1) return "";
  return base.slice(dot + 1);
}

export function isSkippedAttachmentName(name: string): boolean {
  return SKIP_NAMES.has(basename(name).toLowerCase());
}

/** The MIME type a file name implies; `application/octet-stream` when it implies none. */
export function mimeFromName(name: string): string {
  const ext = attachmentExtension(name);
  if (!ext) return "application/octet-stream";
  return MIME_BY_EXT[ext] ?? (TEXT_EXTS.has(ext) ? "text/plain" : "application/octet-stream");
}

/** A file's MIME type: what its name implies, else the type the platform reported. */
export function attachmentMime(name: string, reported: string | null | undefined): string {
  const fromName = mimeFromName(name);
  if (reported && reported !== "application/octet-stream") {
    if (fromName !== "application/octet-stream") return fromName;
    return reported;
  }
  return fromName;
}

export function kindFromMime(mimeType: string): AttachmentKind {
  if (mimeType.startsWith("image/")) return "image";
  if (mimeType.startsWith("audio/")) return "audio";
  return "file";
}

/** How an attachment draws: an image and audio as `kindFromMime` sorts them, then video by type and archives by name. */
export type AttachmentCategory = "image" | "video" | "audio" | "archive" | "file";
/** The archive names the phone mockup draws as one (app.js:309). */
const ARCHIVE_NAME = /\.(zip|tar|gz|tgz|rar|7z)$/i;
export function attachmentCategory(name: string, mimeType: string): AttachmentCategory {
  const mime = attachmentMime(name, mimeType), kind = kindFromMime(mime);
  if (kind === "image" || kind === "audio") return kind;
  if (mime.startsWith("video/")) return "video";
  return ARCHIVE_NAME.test(name) ? "archive" : "file";
}

type QueuedSource = { name: string; blobId?: string | null; path?: string | null };
/** A queued message's file as its row draws it, under a key unique within the message. */
export type QueuedFile<T extends QueuedSource = QueuedSource> = { key: string; file: T };
/**
 * Every file a queued message carries, whichever device queued it: an uploaded blob, a path on
 * the machine, or a name alone. The same file attached twice keeps both rows.
 */
export function queuedFiles<T extends QueuedSource>(files: readonly T[] | null | undefined): QueuedFile<T>[] {
  return (files ?? []).map((file, index) => ({ key: `${index}:${file.blobId ?? file.path ?? file.name}`, file }));
}

/** A name for a file the platform handed over without one. */
export function fallbackAttachmentName(mimeType: string): string {
  if (mimeType === "image/png") return "image.png";
  if (mimeType === "image/jpeg" || mimeType === "image/jpg") return "image.jpg";
  if (mimeType === "image/gif") return "image.gif";
  if (mimeType === "image/webp") return "image.webp";
  if (mimeType.startsWith("image/")) return "image";
  if (mimeType.startsWith("audio/")) return "audio";
  return "attachment";
}

type Attachable = { id: string; path?: string };

function uniqueAttachments<T extends Attachable>(existing: readonly T[], incoming: readonly T[]): T[] {
  const next = [...existing];
  for (const file of incoming) {
    const duplicate = next.some((item) => (item.path && file.path && item.path === file.path) || item.id === file.id);
    if (duplicate) continue;
    next.push(file);
  }
  return next;
}

/** `existing` plus the new files, without repeats, up to the backend's attachment count. */
export function mergeAttachments<T extends Attachable>(existing: readonly T[], incoming: readonly T[]): T[] {
  return uniqueAttachments(existing, incoming).slice(0, MAX_ATTACHMENTS);
}

/** What `mergeAttachments` left out, naming the limit; null when everything fit. */
export function attachmentLimitWarning<T extends Attachable>(existing: readonly T[], incoming: readonly T[], accepted: readonly T[], omittedCount = 0): string | null {
  const actual = uniqueAttachments(existing, incoming).length + omittedCount;
  return actual > MAX_ATTACHMENTS
    ? `Attached ${accepted.length - existing.length} of ${actual - existing.length} new files (${accepted.length} total); attachments=${MAX_ATTACHMENTS}, asked for ${actual}.`
    : null;
}

/** Why a batch cannot be attached at all: its first file over the backend's upload size; null when none is. */
export function attachmentSizeError(files: readonly { name: string; size: number }[], count = files.length): string | null {
  const oversized = files.find((file) => file.size > MAX_ATTACHMENT_BYTES);
  return oversized
    ? `Attached 0 of ${count} files; blob_upload_bytes=${MAX_ATTACHMENT_BYTES}, asked for ${oversized.size} (${oversized.name}).`
    : null;
}

/** Byte count in the units a file manager would show. */
export function formatFileSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const units = ["KB", "MB", "GB"];
  let size = bytes / 1024;
  let unit = 0;
  while (size >= 1024 && unit < units.length - 1) {
    size /= 1024;
    unit += 1;
  }
  return `${size < 10 ? size.toFixed(1) : Math.round(size)} ${units[unit]}`;
}

/** A file chip's second line, as every app draws it: its extension (up to five letters, else FILE) and size. */
export function attachmentMeta(name: string, size: number): string {
  return `${attachmentExtension(name).toUpperCase().slice(0, 5) || "FILE"} · ${formatFileSize(size)}`;
}
