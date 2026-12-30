import * as demo from "../fixtures/demo/blobs";
import * as empty from "../fixtures/empty/blobs";
import * as stress from "../fixtures/stress/blobs";
import { decodeBase64, encodeBase64 } from "../base64";
import type { MockContext, MockDomain } from "../state";
import { checkLimit } from "../../errors";

import { imageBytes } from "../sessionFixtures";
export interface MockBlob { bytes: number[]; name: string; mimeType: string; size?: number; owners?: string[] }
declare module "../state" { interface MockSlices { blobs: Record<string, MockBlob> } }
const fixtures = { demo, empty, stress, agents: demo };

export function blobMetadata(ctx: MockContext, id: string) {
  const blob = ctx.slice("blobs")[id];
  if (!blob) return ctx.fail("not_found", undefined, `Unknown blob ${id}`);
  const size = blob.size ?? blob.bytes.length;
  if (blob.bytes.length !== size) ctx.fail("not_found", undefined, `Blob ${id} is not complete`);
  return { name: blob.name, mimeType: blob.mimeType, size };
}
export function noteImageType(ctx: MockContext, name: string, size: number) {
  const types: Record<string, string> = { png: "image/png", jpg: "image/jpeg", jpeg: "image/jpeg", gif: "image/gif", webp: "image/webp", svg: "image/svg+xml" };
  const extension = name.split(".").pop()?.toLowerCase() ?? "";
  const mimeType = types[extension];
  if (!mimeType) ctx.fail("bad_request", undefined, "Drop a PNG, JPG, GIF, WebP, or SVG image.");
  // crates/features/context/src/notes.rs: IMAGE_BYTES.
  checkLimit("note_image_bytes", 20 * 1024 * 1024, size);
  return mimeType;
}
export function ingestNoteImagePath(ctx: MockContext, input: string) {
  const path = input.startsWith("~/") ? ctx.world.home + input.slice(1) : input;
  if (!path.startsWith("/") || path.includes("\0")) ctx.fail("bad_request", undefined, "Image path must be absolute");
  const parts: string[] = [];
  for (const part of path.split("/")) {
    if (part === "..") parts.pop();
    else if (part && part !== ".") parts.push(part);
  }
  const normalized = "/" + parts.join("/");
  const node = ctx.slice("files").environments[ctx.env ?? "local"]?.[normalized];
  if (!node) ctx.fail("not_found", undefined, `Path not found: ${input}`);
  if (node.kind === "directory") ctx.fail("bad_request", undefined, `Not a file: ${input}`);
  const bytes = node.kind === "binary" ? node.bytes : Array.from(new TextEncoder().encode(node.content));
  const size = node.kind === "binary" ? node.size : bytes.length;
  const name = parts[parts.length - 1];
  const mimeType = noteImageType(ctx, name, size);
  if (size !== bytes.length) ctx.fail("not_found", "fixture_bytes_unavailable", `Image bytes unavailable: ${input}`);
  const id = crypto.randomUUID();
  ctx.slice("blobs")[id] = { bytes: [...bytes], size, name, mimeType, owners: [] };
  return id;
}
export function bindBlobToNote(ctx: MockContext, id: string, noteId: string) {
  blobMetadata(ctx, id);
  const blob = ctx.slice("blobs")[id], owner = "note:" + noteId;
  blob.owners ??= [];
  if (!blob.owners.includes(owner)) blob.owners.push(owner);
}
export function bindSessionBlobs(ctx: MockContext, ids: readonly (string | null | undefined)[], sessionId: string) {
  const present = ids.filter((id): id is string => id != null);
  for (const id of present) blobMetadata(ctx, id);
  for (const id of present) {
    const blob = ctx.slice("blobs")[id], owner = "session:" + sessionId;
    blob.owners ??= [];
    if (!blob.owners.includes(owner)) blob.owners.push(owner);
  }
}
export function unbindAndKeepSessionBlobs(ctx: MockContext, sessionId: string) {
  for (const blob of Object.values(ctx.slice("blobs"))) blob.owners = blob.owners?.filter(value => value !== "session:" + sessionId);
}
export function releaseSessionBlobs(ctx: MockContext, sessionId: string) {
  const owner = "session:" + sessionId;
  for (const [id, blob] of Object.entries(ctx.slice("blobs"))) {
    if (!blob.owners?.includes(owner)) continue;
    blob.owners = blob.owners.filter(value => value !== owner);
    if (!blob.owners.length) delete ctx.slice("blobs")[id];
  }
}
export function releaseNoteBlobs(ctx: MockContext, noteId: string) {
  let released = false;
  for (const [id, blob] of Object.entries(ctx.slice("blobs"))) {
    const owner = "note:" + noteId;
    if (!blob.owners?.includes(owner)) continue;
    released = true;
    blob.owners = blob.owners.filter(value => value !== owner);
    if (!blob.owners.length) delete ctx.slice("blobs")[id];
  }
  return released;
}
export function holdInboxBlob(ctx: MockContext, bytes: readonly number[]) {
  // crates/workflows/inbox/src/media.rs:55, MAX_MEDIA_BYTES.
  checkLimit("max_media_bytes", 25 * 1024 * 1024, bytes.length);
  const blobId = crypto.randomUUID(), name = "media", mimeType = "image/png";
  ctx.slice("blobs")[blobId] = { bytes: [...bytes], name, mimeType, owners: ["inbox:" + blobId] };
  return { blobId, name, mimeType, size: bytes.length };
}
export function releaseInboxBlob(ctx: MockContext, id: string) {
  const blob = ctx.slice("blobs")[id];
  if (!blob?.owners?.includes("inbox:" + id)) return;
  blob.owners = blob.owners.filter(owner => owner !== "inbox:" + id);
  if (!blob.owners.length) delete ctx.slice("blobs")[id];
}
export const blobsDomain = {
  createSlice: (scenario) => {
    const blobs: Record<string, MockBlob> = structuredClone(fixtures[scenario].blobs);
    for (const blob of Object.values(blobs)) blob.owners = ["session:session-rich"];
    if (scenario !== "empty") blobs["11111111-1111-4111-8111-111111111111"] = { bytes: [...imageBytes], name: "architecture.png", mimeType: "image/png", owners: ["note:note-architecture"] };
    return { blobs };
  },
  methods: {
    "blobs.upload": (ctx, params) => {
      const { id, name, mimeType, size, offset, data } = params;
      if (!/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(id)) ctx.fail("bad_request", undefined, "Blob id must be a lowercase hyphenated UUID");
      // crates/core/runtime/src/backend/blobs.rs:52-55, UPLOAD_LIMIT.
      checkLimit("blob_upload_bytes", 20 * 1024 * 1024, size);
      checkLimit("blob_name_chars", 255, [...name].length);
      checkLimit("blob_mime_chars", 128, [...mimeType].length);
      if (!name.trim() || !mimeType.trim()) ctx.fail("bad_request", undefined, "Blob name and MIME type must not be empty");
      const body = data.replace(/=+$/, ""), padding = data.length - body.length;
      if (data.length % 4 || padding > 2 || !/^[A-Za-z0-9+/]*$/.test(body)) ctx.fail("bad_request", undefined, "The data is not valid base64");
      checkLimit("blob_chunk_bytes", 512 * 1024, data.length / 4 * 3 - padding);
      const bytes = decodeBase64(data);
      if (encodeBase64(bytes) !== data) ctx.fail("bad_request", undefined, "The data is not valid base64");
      const end = offset + bytes.length;
      if (offset < 0 || end > size) ctx.fail("bad_request", undefined, `Chunk at ${offset} ends past blob ${id}'s ${size} bytes`);
      const blobs = ctx.slice("blobs");
      let blob = blobs[id];
      if (blob && (blob.name !== name || blob.mimeType !== mimeType || (blob.size ?? blob.bytes.length) !== size)) ctx.fail("conflict", "blob_chunk_mismatch", "Blob declaration differs from its first chunk");
      const received = blob?.bytes.length ?? 0;
      if (offset > received || offset < received && end > received) ctx.fail("bad_request", undefined, `Blob ${id} holds ${received} bytes, asked for offset ${offset}`);
      if (offset < received || blob && received === size) {
        if (bytes.some((byte, index) => blob.bytes[offset + index] !== byte)) ctx.fail("conflict", "blob_chunk_mismatch", "Chunk differs from the bytes already received");
      } else {
        blob ??= blobs[id] = { bytes: [], size, name, mimeType, owners: [] };
        for (let index = 0; index < bytes.length; index++) blob.bytes[offset + index] = bytes[index];
      }
      return { id, offset: blob.bytes.length, complete: blob.bytes.length === size };
    },
    "blobs.read": (ctx, { id, offset, length }) => {
      blobMetadata(ctx, id);
      const blob = ctx.slice("blobs")[id];
      if (!blob) return ctx.fail("not_found", undefined, `Unknown blob ${id}`);
      // server/src/domains/backend/blobs.rs: READ_BYTES is 512 KiB rounded down to a multiple of three.
      const asked = length ?? 524286;
      checkLimit("blob_read_bytes", 524286, asked);
      if (offset > blob.bytes.length || offset < 0) ctx.fail("bad_request", undefined, `Offset ${offset} is outside blob ${id}'s ${blob.bytes.length} bytes`);
      const remaining = blob.bytes.length - offset;
      const count = remaining <= asked ? remaining : asked - asked % 3;
      if (count === 0 && remaining > 0) ctx.fail("bad_request", undefined, `A read of ${asked} bytes returns nothing; ask for at least 3`);
      const end = offset + count;
      const bytes = blob.bytes.slice(offset, end);
      return { name: blob.name, mimeType: blob.mimeType, data: encodeBase64(bytes), offset: offset + bytes.length, size: blob.bytes.length };
    },
  }, topics: {},
} satisfies MockDomain;
