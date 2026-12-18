import { deflateRawSync } from "node:zlib";

export const MAX_FRAME_BYTES = 4 * 1024 * 1024;
export const MULTIPLEXED_PART_BYTES = 512 * 1024;
export const DEFLATE_THRESHOLD_BYTES = 1024;
export const DEFLATE_LEVEL = 3;
export const MAX_TERMINAL_CHUNK_BYTES = 64 * 1024;
export const KIND_TERMINAL_OUTPUT = 0x01;
export const KIND_TERMINAL_REPLAY = 0x02;
export const KIND_DEFLATE_TEXT = 0x03;
export const KIND_TERMINAL_INPUT = 0x81;
export const KIND_TERMINAL_REPLY = 0x82;

type PartHeader = { of: number; id?: number };

function partText(header: PartHeader, index: number, count: number, chunk: string): string {
  return JSON.stringify({ t: "part", of: header.of, index, count, chunk, ...(header.id === undefined ? {} : { id: header.id }) });
}

function utf8Width(code: number): number {
  return code < 0x80 ? 1 : code < 0x800 ? 2 : code < 0x10000 ? 3 : 4;
}

function escapedWidth(code: number): number {
  if (code === 0x22 || code === 0x5c || code === 0x0a || code === 0x0d || code === 0x09 || code === 0x08 || code === 0x0c) return 2;
  return code < 0x20 ? 6 : utf8Width(code);
}

function chunkBudget(header: PartHeader): number {
  return MAX_FRAME_BYTES - Buffer.byteLength(partText(header, 0xffff_ffff, 0xffff_ffff, ""));
}

function boundedChunkEnd(text: string, start: number, max: number, budget: number): number {
  let end = start;
  let rawBytes = 0;
  let escapedBytes = 0;
  while (end < text.length) {
    let unitEnd = end;
    let unitRaw = 0;
    let unitEscaped = 0;
    const take = () => {
      const code = text.codePointAt(unitEnd)!;
      unitRaw += utf8Width(code);
      unitEscaped += escapedWidth(code);
      unitEnd += code > 0xffff ? 2 : 1;
    };
    if (text.charCodeAt(end) === 0x5c) {
      if (end + 1 >= text.length) break;
      take();
      if (text.charCodeAt(unitEnd) === 0x75) {
        if (unitEnd + 5 > text.length) break;
        for (let digit = 0; digit < 5; digit++) take();
      } else take();
    } else take();
    if (escapedBytes + unitEscaped > budget || (end > start && rawBytes + unitRaw > max)) break;
    end = unitEnd;
    rawBytes += unitRaw;
    escapedBytes += unitEscaped;
  }
  return end;
}

let nextOf = 1;

export function splitParts(frameText: string, max: number, id: number | undefined): string[] {
  const header: PartHeader = { of: nextOf++, ...(id === undefined ? {} : { id }) };
  const budget = chunkBudget(header);
  const chunks: string[] = [];
  let start = 0;
  while (start < frameText.length) {
    const end = boundedChunkEnd(frameText, start, max, budget);
    if (end === start) throw new Error("a frame ends inside a JSON escape");
    chunks.push(frameText.slice(start, end));
    start = end;
  }
  return chunks.map((chunk, index) => partText(header, index, chunks.length, chunk));
}

export function textMessages(frameText: string, multiplexed: boolean, id: number | undefined): string[] {
  const max = multiplexed ? MULTIPLEXED_PART_BYTES : MAX_FRAME_BYTES;
  if (Buffer.byteLength(frameText) <= max) return [frameText];
  return splitParts(frameText, max, multiplexed ? id : undefined);
}

export function deflateText(text: string): Buffer {
  const bytes = Buffer.from(text, "utf8");
  const header = Buffer.alloc(5);
  header.writeUInt8(KIND_DEFLATE_TEXT, 0);
  header.writeUInt32BE(bytes.length, 1);
  return Buffer.concat([header, deflateRawSync(bytes, { level: DEFLATE_LEVEL })]);
}

export function terminalFrames(kind: typeof KIND_TERMINAL_OUTPUT | typeof KIND_TERMINAL_REPLAY, sub: number, bytes: Uint8Array, offset = 0): Buffer[] {
  const frames: Buffer[] = [];
  let at = 0;
  do {
    const header = Buffer.alloc(kind === KIND_TERMINAL_OUTPUT ? 17 : 9);
    header.writeUInt8(kind, 0);
    header.writeBigUInt64LE(BigInt(sub), 1);
    if (kind === KIND_TERMINAL_OUTPUT) header.writeBigUInt64LE(BigInt(offset + at), 9);
    frames.push(Buffer.concat([header, bytes.subarray(at, at + MAX_TERMINAL_CHUNK_BYTES)]));
    at += MAX_TERMINAL_CHUNK_BYTES;
  } while (at < bytes.length);
  return frames;
}

export type InputFrame = { sub: number; bytes: Uint8Array; frame: { seq: number } | { reply: true } };

export function decodeInput(data: Buffer): InputFrame | undefined {
  const kind = data.length ? data.readUInt8(0) : 0;
  if (kind === KIND_TERMINAL_INPUT && data.length >= 17)
    return { sub: Number(data.readBigUInt64LE(1)), frame: { seq: Number(data.readBigUInt64LE(9)) }, bytes: new Uint8Array(data.subarray(17)) };
  if (kind === KIND_TERMINAL_REPLY && data.length >= 9)
    return { sub: Number(data.readBigUInt64LE(1)), frame: { reply: true }, bytes: new Uint8Array(data.subarray(9)) };
  return undefined;
}
