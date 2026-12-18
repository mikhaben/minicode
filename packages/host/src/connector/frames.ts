import type { ByeReason, EndReason, ErrorCode, Part, ServerFrame } from "@minicode/protocol";
import { HostError, limitError } from "../errors";
import { Inflate, strFromU8 } from "fflate";

// CH22: backend MAX_FRAME_BYTES, including wire-size-aware part splitting.
const MAX_DEFLATE_TEXT_BYTES = 4 * 1024 * 1024;
// RFC1951: max match 258, at least one length and one distance bit: <=1032 output bytes per input byte.
const MAX_INFLATE_RATIO = 1032;
// Input bytes per push, 4064: one push inflates at most the 4 MiB cap, plus the few matches a byte
// carried over from the previous push can finish, and fflate's callback runs once per push, so a
// bomb stops within its declared length plus 4 MiB (8 MiB at the cap; policy accepted in the
// perf-sync triage, 2026-10-12). Every push sets up an output buffer of at least 128 KiB, so the
// size never shrinks with the frame or the bytes left. A 1.3 KB session delta took 3.07 ms and
// 37.7 MiB of buffers in pushes of declared / 1032 bytes, 0.13 ms and 0.4 MiB in one push; a
// 512 KiB part of code-like JSON 21.1 ms in 508-byte pushes, 18.2 ms in these (node --jitless,
// Apple M5 Pro; the part's a median of 5).
const PUSH_BYTES = Math.floor(MAX_DEFLATE_TEXT_BYTES / MAX_INFLATE_RATIO);
export function decodeDeflateText(data: ArrayBuffer): string {
  if (data.byteLength < 5) throw new HostError("Invalid deflate frame header", { kind: "protocol" });
  const declared = new DataView(data).getUint32(1);
  if (declared > MAX_DEFLATE_TEXT_BYTES) throw limitError("deflate_text_bytes", MAX_DEFLATE_TEXT_BYTES, declared);
  const output = new Uint8Array(declared); let produced = 0;
  const inflater = new Inflate(chunk => {
    produced += chunk.length;
    if (produced > declared) throw limitError("deflate_text_bytes", declared, produced);
    output.set(chunk, produced - chunk.length);
  });
  const bytes = new Uint8Array(data, 5);
  try {
    for (let offset = 0; offset < bytes.length;) {
      const end = Math.min(bytes.length, offset + PUSH_BYTES);
      inflater.push(bytes.subarray(offset, end), end === bytes.length); offset = end;
    }
    if (bytes.length === 0) inflater.push(bytes, true);
    if (produced !== declared) throw new Error(`Declared ${declared} bytes, inflated ${produced}`);
    return strFromU8(output);
  } catch (error) {
    if (error instanceof HostError) throw error;
    throw new HostError(error instanceof Error ? error.message : "Invalid deflate payload", { kind: "protocol" });
  }
}

export function stableJSON(value: unknown): string {
  if (Array.isArray(value)) return `[${value.map(stableJSON).join(",")}]`;
  if (value && typeof value === "object") {
    const record = value as Record<string, unknown>;
    return `{${Object.keys(record).sort().filter(key => record[key] !== undefined).map(key => `${JSON.stringify(key)}:${stableJSON(record[key])}`).join(",")}}`;
  }
  return JSON.stringify(value);
}

const integer = (value: unknown): value is number => typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
const strings = (value: unknown): value is string[] => Array.isArray(value) && value.every(item => typeof item === "string");
const errorCodes: Record<ErrorCode, true> = {
  bad_request: true, forbidden: true, not_found: true, conflict: true, busy: true, limit_exceeded: true,
  unsupported: true, unavailable: true, timeout: true, cancelled: true, interaction_required: true, internal: true, unknown: true,
};
const endReasons: Record<EndReason, true> = {
  unsubscribed: true, not_found: true, forbidden: true, environment_offline: true, limit_exceeded: true,
  failed: true, shutdown: true, unknown: true, overflow: true, gap: true,
};
const byeReasons: Record<ByeReason, true> = {
  protocol_mismatch: true, hello_required: true, hello_timeout: true, duplicate_hello: true, duplicate_client: true,
  invalid_frame: true, limit_exceeded: true, shutdown: true, unresponsive: true, revoked: true, replaced: true, grant_refused: true, unknown: true,
};
function validError(value: unknown): boolean {
  if (!value || typeof value !== "object") return false;
  const error = value as Record<string, unknown>;
  if (typeof error.code !== "string" || typeof error.message !== "string" || typeof error.retryable !== "boolean" || typeof error.uncertain !== "boolean") return false;
  if (error.reason != null && typeof error.reason !== "string") return false;
  if (error.limit != null) {
    if (typeof error.limit !== "object") return false;
    const limit = error.limit as Record<string, unknown>;
    if (typeof limit.name !== "string" || !integer(limit.max) || !integer(limit.actual)) return false;
  }
  if (!Object.prototype.hasOwnProperty.call(errorCodes, error.code)) error.code = "unknown";
  return true;
}

export function parseFrame(text: string): ServerFrame {
  const value: unknown = JSON.parse(text);
  if (!value || typeof value !== "object") throw new HostError("Invalid server frame", { kind: "protocol" });
  const frame = value as Record<string, unknown>;
  let valid = false;
  switch (frame.t) {
    case "welcome": valid = integer(frame.protocol) && typeof frame.bootId === "string" && typeof frame.environmentId === "string" &&
      typeof frame.build === "string" && (frame.namespace === "dev" || frame.namespace === "prod") && strings(frame.methods) && strings(frame.topics) && strings(frame.capabilities); break;
    case "res": valid = integer(frame.id) && (Object.prototype.hasOwnProperty.call(frame, "ok") || validError(frame.err)); break;
    case "snap": case "evt": valid = integer(frame.id) && typeof frame.cursor === "string" && Object.prototype.hasOwnProperty.call(frame, "data"); break;
    case "end":
      valid = integer(frame.id) && typeof frame.reason === "string" && (frame.resumeCursor == null || typeof frame.resumeCursor === "string") && (frame.error == null || validError(frame.error));
      if (valid && !Object.prototype.hasOwnProperty.call(endReasons, frame.reason as string)) frame.reason = "unknown";
      break;
    case "bye":
      valid = typeof frame.reason === "string" && typeof frame.message === "string" && Array.isArray(frame.supported) && frame.supported.every(integer);
      if (valid && !Object.prototype.hasOwnProperty.call(byeReasons, frame.reason as string)) frame.reason = "unknown";
      break;
    case "part": valid = integer(frame.of) && integer(frame.index) && integer(frame.count) && frame.count > 0 && typeof frame.chunk === "string" && (frame.id == null || integer(frame.id)); break;
  }
  if (!valid) throw new HostError("Invalid server frame", { kind: "protocol" });
  return value as ServerFrame;
}

export class FrameFailure extends Error {
  constructor(readonly id: number | undefined, readonly error: HostError) { super(error.message); }
}

// C11: the Rust client's max_reassembled_bytes, above the daemon's 64 MiB message cap.
const MAX_REASSEMBLED_BYTES = 80 * 1024 * 1024;
// RFC 3629 byte widths; lone UTF-16 surrogates encode as U+FFFD, like TextEncoder.
function utf8Bytes(text: string): number {
  let bytes = 0;
  for (let index = 0; index < text.length; index++) {
    const code = text.charCodeAt(index);
    if (code < 0x80) bytes++;
    else if (code < 0x800) bytes += 2;
    else if (code >= 0xd800 && code <= 0xdbff && index + 1 < text.length && text.charCodeAt(index + 1) >= 0xdc00 && text.charCodeAt(index + 1) <= 0xdfff) { bytes += 4; index++; }
    else bytes += 3;
  }
  return bytes;
}
export function createReassembler() {
  // `units` is the UTF-16 length received; `bytes` the exact UTF-8 size, counted only once `units` could pass the cap.
  const parts = new Map<number, { id: number; count: number; next: number; units: number; bytes?: number; chunks: string[] }>();
  function discard(id: number) { for (const [of, part] of parts) if (part.id === id) parts.delete(of); }
  return {
    clear: () => parts.clear(), discard,
    accept(frame: Part): ServerFrame | undefined {
      let part = parts.get(frame.of);
      if (!part) {
        if (frame.id == null || !Number.isSafeInteger(frame.id)) throw new HostError("Part without an id", { kind: "protocol" });
        part = { id: frame.id, count: frame.count, next: 0, units: 0, chunks: [] };
        if ([...parts.values()].some(other => other.id === part!.id)) {
          discard(part.id);
          throw new FrameFailure(part.id, new HostError("Second part sequence for the same id", { kind: "protocol" }));
        }
        parts.set(frame.of, part);
      }
      if (frame.index !== part.next || frame.count !== part.count || frame.id !== part.id) {
        parts.delete(frame.of);
        throw new FrameFailure(part.id, new HostError("Parts arrived out of order", { kind: "protocol" }));
      }
      // A UTF-16 unit is at most 3 UTF-8 bytes, so while three times the units stays within the cap the
      // bytes do too. Past that bound the bytes are counted, exactly, so a limit names the real size.
      // Counting every character cost 45.6 ms per 3.1 MB frame in 7 parts (node --jitless, Apple M5 Pro).
      part.units += frame.chunk.length;
      if (part.units * 3 > MAX_REASSEMBLED_BYTES) {
        part.bytes = (part.bytes ?? part.chunks.reduce((sum, chunk) => sum + utf8Bytes(chunk), 0)) + utf8Bytes(frame.chunk);
        if (part.bytes > MAX_REASSEMBLED_BYTES) {
          parts.delete(frame.of);
          throw new FrameFailure(part.id, limitError("max_reassembled_bytes", MAX_REASSEMBLED_BYTES, part.bytes));
        }
      }
      part.chunks.push(frame.chunk);
      part.next++;
      if (part.next !== part.count) return;
      parts.delete(frame.of);
      let joined: ServerFrame;
      try { joined = parseFrame(part.chunks.join("")); }
      catch { throw new FrameFailure(part.id, new HostError("Invalid reassembled frame", { kind: "protocol" })); }
      if ("id" in joined && joined.id !== part.id) throw new FrameFailure(part.id, new HostError("Reassembled frame id mismatch", { kind: "protocol" }));
      return joined;
    },
  };
}
