import { HostError, type HostDataSource } from "@minicode/host";
import { attachmentMime } from "./attachments";
import { readBlob } from "./blobs";
import { joinPath } from "./paths";

/** A file a phone can open: an uploaded blob, or a path on the machine. */
export type FilePreviewFile = { name: string; mimeType?: string; size?: number; blobId?: string | null; path?: string | null };
export type FilePreviewKind = "image" | "markdown" | "text";
export type FilePreview = { kind: "image"; uri: string } | { kind: "markdown" | "text"; text: string } | { kind: "binary" | "non-utf8"; size: number };

/** The machine's upload cap (backend `blobs.rs`) and `files.readBytes`' preview limit (`files/read.rs`), so no image it holds as a preview is refused. */
export const FILE_PREVIEW_IMAGE_BYTES = 20 * 1024 * 1024;
/** The machine's `files.readText` limit (backend `files/read.rs` TEXT), so a blob and a path open alike. */
export const FILE_PREVIEW_TEXT_BYTES = 8 * 1024 * 1024;

const IMAGE_TYPES = new Set(["image/png", "image/jpeg", "image/gif", "image/webp", "image/heic", "image/heif"]);
const MARKDOWN_NAME = /\.(md|markdown|mdx)$/i;

export function isSvgFile(name: string, mimeType?: string | null): boolean {
  return /\.svg$/i.test(name) || attachmentMime(name, mimeType) === "image/svg+xml";
}

export function filePreviewKind(name: string, mimeType?: string | null): FilePreviewKind {
  const mime = attachmentMime(name, mimeType);
  if (isSvgFile(name, mime)) return "text";
  if (IMAGE_TYPES.has(mime)) return "image";
  if (MARKDOWN_NAME.test(name)) return "markdown";
  return "text";
}

/** The file an agent's inline `path` names, relative to the session's folder. */
export function fileFromReference(reference: string, cwd: string): FilePreviewFile {
  const path = reference.startsWith("/") || reference.startsWith("~") ? reference : joinPath(cwd, reference);
  return { name: reference.split("/").pop() ?? reference, path };
}

const BASE64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const SEXTETS = new Map([...BASE64].map((char, index) => [char, index]));
/** UTF-8 text from base64 pages, each whole; a broken sequence reads as U+FFFD, for a file that wasn't text after all. */
export function textOfBase64(pages: readonly string[]): string {
  return decodedText(pages).text;
}

function decodedText(pages: readonly string[]): { text: string; kind?: "binary" | "non-utf8" } {
  const units: number[] = [];
  let output = "", need = 0, point = 0, minimum = 0, nul = false, invalid = false;
  const flush = () => { output += String.fromCharCode(...units); units.length = 0; };
  const put = (code: number) => {
    if (code > 0xffff) { const value = code - 0x10000; units.push(0xd800 + (value >> 10), 0xdc00 + (value & 0x3ff)); } else units.push(code);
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
  if (actual !== undefined && actual > max) throw new Error(`This file is too large to preview. ${name}=${max}, asked for ${actual}`);
}
type PreviewHost = Pick<HostDataSource, "call">;
async function imageBytes(host: PreviewHost, path: string, env: string | undefined, signal: AbortSignal | undefined): Promise<string> {
  const pages: string[] = [];
  for (let offset = 0; ;) {
    const page = await host.call("files.readBytes", { path, offset, purpose: "preview" }, { env, signal });
    checkSize("file_preview_image_bytes", FILE_PREVIEW_IMAGE_BYTES, page.size);
    pages.push(page.data);
    if (page.eof) return pages.join("");
    offset = page.offset;
  }
}

/** Reads a file for its read-only preview from machine `env`. A file over a limit or gone fails with what to tell the reader. */
export async function readFilePreview(host: PreviewHost, file: FilePreviewFile, env: string | undefined, signal?: AbortSignal): Promise<FilePreview> {
  const kind = filePreviewKind(file.name, file.mimeType);
  if (!file.blobId && !file.path) throw new Error(`${file.name} is no longer on this machine`);
  if (kind === "image") {
    checkSize("file_preview_image_bytes", FILE_PREVIEW_IMAGE_BYTES, file.size);
    if (file.blobId) {
      const blob = await readBlob(host, { id: file.blobId, env, signal, accept: mime => mime.startsWith("image/") });
      return { kind, uri: `data:${blob.mimeType};base64,${blob.chunks.join("")}` };
    }
    return { kind, uri: `data:${attachmentMime(file.name, file.mimeType)};base64,${await imageBytes(host, file.path!, env, signal)}` };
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
    let info;
    try {
      info = await host.call("files.inspect", { paths: [file.path!] }, { env, signal });
    } catch (inspection) {
      throw new Error(`${error.message}. Couldn’t read file size: ${inspection instanceof Error ? inspection.message : String(inspection)}`);
    }
    const found = info.files[0];
    if (!found) throw new Error(`${error.message}. File size is unavailable.`);
    return { kind: error.wire?.reason === "binary_file" ? "binary" : "non-utf8", size: found.size };
  }
}
