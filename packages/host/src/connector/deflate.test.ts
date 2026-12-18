import { expect, it, vi } from "vitest";
import { deflateSync, Inflate, strToU8 } from "fflate";
import { decodeDeflateText } from "./frames";
import { setup } from "./socket.testHelpers";

function envelope(bytes: Uint8Array, length: number): ArrayBuffer {
  const result = new ArrayBuffer(5 + bytes.length); const view = new DataView(result);
  view.setUint8(0, 3); view.setUint32(1, length); new Uint8Array(result, 5).set(bytes); return result;
}
const compressed = (text: string) => { const bytes = strToU8(text); return envelope(deflateSync(bytes), bytes.length); };

/** RFC1951 fixed tree: literal0, then length258/distance1 until >=1GiB, then EOB. */
function bomb(): Uint8Array {
  const matches = Math.ceil((1024 ** 3 - 1) / 258);
  const bytes = new Uint8Array(Math.ceil((3 + 8 + matches * 13 + 7) / 8)); let bit = 0;
  const put = (value: number, count: number) => { for (let index = 0; index < count; index++, bit++) bytes[bit >>> 3] |= ((value >>> index) & 1) << (bit & 7); };
  put(3, 3); put(12, 8); for (let index = 0; index < matches; index++) { put(163, 8); put(0, 5); } put(0, 7);
  return bytes;
}
/** Decodes `data` while recording each push's input size and the bytes inflated before and through the last callback. */
function traced(data: ArrayBuffer) {
  const seen = { produced: 0, previous: 0, chunks: 0, pushes: [] as number[] };
  const push = Inflate.prototype.push;
  vi.spyOn(Inflate.prototype, "push").mockImplementation(function (input, final) {
    seen.pushes.push(input.length);
    const receiver = this.ondata;
    this.ondata = (chunk, done) => { seen.previous = seen.produced; seen.produced += chunk.length; seen.chunks++; receiver(chunk, done); };
    try { push.call(this, input, final); } finally { this.ondata = receiver; }
  });
  return { seen, run: () => decodeDeflateText(data) };
}

const CAP = 4 * 1024 * 1024;
/** Input bytes per push: the cap over RFC1951's 1032 output bytes per input byte. */
const PUSH = Math.floor(CAP / 1032);
// One push inflates at most CAP bytes, and one byte's carried bits can finish <=8 matches.
const PUSH_OUTPUT = CAP + 8 * 258;

it("deflate_bomb_refused_early", () => {
  const { seen, run } = traced(envelope(bomb(), 4096));
  try {
    expect(run).toThrow(expect.objectContaining({ wire: expect.objectContaining({ code: "limit_exceeded" }) }));
    expect(seen.chunks).toBeGreaterThan(0); expect(seen.previous).toBeLessThanOrEqual(4096);
    expect(seen.produced).toBeLessThanOrEqual(4096 + PUSH_OUTPUT);
  } finally { vi.restoreAllMocks(); }
});
// Defect: the push size shrinks with the bytes left, so every message ends in one-byte pushes,
// each setting up fflate's 128 KiB output buffer.
it("deflate pushes a constant input size of the cap / 1032 bytes", () => {
  let text = "", line = 0;
  while (text.length < 200_000) text += `{"id":"tool-${line}","detail":"const value${line} = compute(${line * 7919 % 1000}, \"${(line * 104729).toString(36)}\");"}\n`, line++;
  const { seen, run } = traced(compressed(text));
  try {
    expect(run()).toBe(text);
    expect(seen.pushes.length).toBeGreaterThan(2);
    expect(seen.pushes.slice(0, -1).every(length => length === PUSH)).toBe(true);
    expect(seen.pushes.at(-1)).toBeLessThanOrEqual(PUSH);
  } finally { vi.restoreAllMocks(); }
});
// Defect: a push size that scales with the declared length cuts a 2 KB session delta into
// hundreds of pushes, each setting up a 128 KiB buffer (about 3 ms and 40 MiB of garbage a frame).
it("a small deflate frame inflates in one push", () => {
  let text = "", line = 0;
  while (text.length < 2048) text += `{"id":"b${line}","status":"in_progress","title":"Read file ${(line * 104729).toString(36)}.ts"}\n`, line++;
  const { seen, run } = traced(compressed(text));
  try {
    expect(run()).toBe(text);
    expect(seen.pushes).toHaveLength(1);
  } finally { vi.restoreAllMocks(); }
});
// Defect: a push over the cap / 1032 bytes lets a bomb at the cap inflate past 8 MiB before the
// limit stops it (policy: its declared length plus one push, at most 8 MiB at the 4 MiB cap).
it("a deflate bomb stops within its declared length plus one push", () => {
  const { seen, run } = traced(envelope(bomb(), CAP));
  try {
    expect(run).toThrow(expect.objectContaining({ wire: expect.objectContaining({ limit: expect.objectContaining({ name: "deflate_text_bytes", max: CAP }) }) }));
    expect(seen.previous).toBeLessThanOrEqual(CAP);
    expect(seen.produced).toBeLessThanOrEqual(CAP + PUSH_OUTPUT);
    expect(seen.pushes.every(length => length === PUSH)).toBe(true);
  } finally { vi.restoreAllMocks(); }
});
it("deflate_declared_length_over_cap_refused", () => {
  const push = vi.spyOn(Inflate.prototype, "push");
  try { expect(() => decodeDeflateText(envelope(new Uint8Array(), 4 * 1024 * 1024 + 1))).toThrow(expect.objectContaining({ wire: expect.objectContaining({ limit: { name: "deflate_text_bytes", max: 4 * 1024 * 1024, actual: 4 * 1024 * 1024 + 1 } }) })); expect(push).not.toHaveBeenCalled(); }
  finally { push.mockRestore(); }
});
it("deflate_frame_inflates_in_order", async () => {
  const { connector, clock, open } = setup({ features: [], compress: true }); const socket = await open(); const seen: string[] = [];
  connector.subscribe("machines", {}, { snapshot: (_, cursor) => seen.push(cursor), event: (_, cursor) => seen.push(cursor) });
  const id = socket.frames().find(frame => frame.topic === "machines")!.id;
  socket.frame({ t: "snap", id, cursor: "1", data: [] });
  socket.onmessage?.({ data: compressed(JSON.stringify({ t: "evt", id, cursor: "2", data: [] })) });
  socket.frame({ t: "evt", id, cursor: "3", data: [] }); clock.advance(); expect(seen).toEqual(["1", "2", "3"]); connector.close();
});
it.each(["ws://127.0.0.1/ws", "ws://[::1]/ws", "wss://localhost/ws"])("local_connection_never_compresses: %s", async url => {
  const { connector, open } = setup({ compress: true, connectInfo: async () => ({ url, ticket: "ticket" }) }); const socket = await open();
  expect(socket.frames()[0].features).not.toContain("deflate-v1"); connector.close();
});
it.each(["short", "corrupt"])("rejects %s inflated payload", kind => {
  expect(() => decodeDeflateText(kind === "short" ? envelope(deflateSync(strToU8("{}")), 3) : envelope(new Uint8Array([7]), 2))).toThrow(expect.objectContaining({ kind: "protocol" }));
});
