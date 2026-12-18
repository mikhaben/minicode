import { HostError, limitError } from "../errors";
import type { InputFrame } from "../types";

export function decodeBinary(data: ArrayBuffer): { id: number; kind: "output" | "replay"; offset?: number; bytes: Uint8Array } {
  const view = new DataView(data);
  const kind = data.byteLength ? view.getUint8(0) : 0;
  // BE protocol binary.rs: kind byte, u64 LE sub, and (for output) u64 LE offset.
  const header = kind === 1 ? 17 : 9;
  if ((kind !== 1 && kind !== 2) || data.byteLength < header) throw new HostError("Invalid terminal binary frame", { kind: "protocol" });
  const id = Number(view.getBigUint64(1, true));
  const offset = kind === 1 ? Number(view.getBigUint64(9, true)) : undefined;
  if (!Number.isSafeInteger(id) || (offset !== undefined && !Number.isSafeInteger(offset + data.byteLength - header)))
    throw new HostError("Terminal binary id or offset is not a safe integer", { kind: "protocol" });
  return { id, kind: kind === 1 ? "output" : "replay", offset, bytes: new Uint8Array(data, header).slice() };
}

export function encodeInput(id: number, bytes: Uint8Array, frame: InputFrame): ArrayBuffer {
  // BE binary.rs MAX_TERMINAL_INPUT_BYTES; docs/protocol.md terminal_write_bytes.
  const max = 4 * 1024 * 1024;
  if (bytes.byteLength > max) throw limitError("terminal_write_bytes", max, bytes.byteLength);
  // BE 46be31e8 binary.rs: input is [0x81][sub u64 LE][seq u64 LE][bytes], a reply [0x82][sub u64 LE][bytes].
  const header = "seq" in frame ? 17 : 9;
  const data = new ArrayBuffer(header + bytes.byteLength);
  const view = new DataView(data);
  view.setUint8(0, "seq" in frame ? 0x81 : 0x82);
  view.setBigUint64(1, BigInt(id), true);
  if ("seq" in frame) view.setBigUint64(9, BigInt(frame.seq), true);
  new Uint8Array(data, header).set(bytes);
  return data;
}
