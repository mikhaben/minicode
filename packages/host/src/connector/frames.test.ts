import { expect, it, vi } from "vitest";
import { createReassembler } from "./frames";
import { setup } from "./socket.testHelpers";

it("empty middle and trailing part chunks preserve bytes and completion arrival order", async () => {
  const { connector, clock, open } = setup();
  const socket = await open();
  const seen: { cursor: string; data: unknown }[] = [];
  const receive = (data: unknown, cursor: string) => { seen.push({ cursor, data }); };
  connector.subscribe("skills", {}, { snapshot: receive, event: receive });
  const id = Number(socket.frames().find(frame => frame.t === "sub" && frame.topic === "skills")!.id);
  const data = { skills: [], truncated: false };
  const expected = { t: "snap", id, cursor: "é😀 snapshot", data };
  const text = JSON.stringify(expected), split = text.indexOf('"data"');
  const chunks = [text.slice(0, split), "", text.slice(split), "", ""];
  const parts = chunks.map((chunk, index) => ({ t: "part" as const, of: 1, id, index, count: chunks.length, chunk }));
  const reassembler = createReassembler();
  try {
    socket.frame({ t: "snap", id, cursor: "before", data });
    for (const part of parts.slice(0, -1)) {
      expect(reassembler.accept(part)).toBeUndefined();
      socket.frame(part);
    }
    socket.frame({ t: "evt", id, cursor: "during trailing padding", data });
    clock.advance();
    expect(seen.map(item => item.cursor)).toEqual(["before", "during trailing padding"]);
    const assembled = reassembler.accept(parts[parts.length - 1]);
    expect(new TextEncoder().encode(JSON.stringify(assembled))).toEqual(new TextEncoder().encode(text));
    socket.frame(parts[parts.length - 1]);
    socket.frame({ t: "evt", id, cursor: "after", data });
    clock.advance();
    expect(seen).toEqual([
      { cursor: "before", data }, { cursor: "during trailing padding", data },
      { cursor: expected.cursor, data }, { cursor: "after", data },
    ]);
    expect(connector.status.kind).toBe("open");
  } finally { connector.close(); }
});

it("counts UTF-8 bytes, including surrogate replacement, without encoded chunk copies", () => {
  // C11's existing 80 MiB reassembly cap; the suffix exceeds it by six bytes.
  const max = 80 * 1024 * 1024, prefix = '{"t":"res","id":7,"ok":"';
  const first = prefix + "x".repeat(max - prefix.length - 5);
  const encode = vi.spyOn(TextEncoder.prototype, "encode");
  try {
    const reassembler = createReassembler();
    reassembler.accept({ t: "part", of: 1, id: 7, index: 0, count: 2, chunk: first });
    expect(() => reassembler.accept({ t: "part", of: 1, id: 7, index: 1, count: 2, chunk: 'é😀\ud800"}' }))
      .toThrow(expect.objectContaining({ error: expect.objectContaining({ wire: expect.objectContaining({ limit: { name: "max_reassembled_bytes", max, actual: max + 6 } }) }) }));
    expect(encode).not.toHaveBeenCalled();
  } finally { encode.mockRestore(); }
});

// Defect: every chunk is counted character by character in JS (45.6 ms per 3.1 MB frame under an
// interpreter), although a frame whose UTF-16 length times 3 is within the cap cannot exceed it.
it("a part sequence well under the cap is not counted character by character", () => {
  const text = JSON.stringify({ t: "res", id: 7, ok: "é😀 ".repeat(100_000) });
  const third = Math.ceil(text.length / 3);
  const chunks = [text.slice(0, third), text.slice(third, 2 * third), text.slice(2 * third)];
  const charCodeAt = vi.spyOn(String.prototype, "charCodeAt");
  let joined: unknown, calls: number;
  try {
    const reassembler = createReassembler();
    chunks.forEach((chunk, index) => { joined = reassembler.accept({ t: "part", of: 1, id: 7, index, count: 3, chunk }); });
    calls = charCodeAt.mock.calls.length;
  } finally { charCodeAt.mockRestore(); }
  expect(calls).toBe(0);
  expect(joined).toEqual(JSON.parse(text));
});

// Defect: the exact count starts at the part that crosses the cheap bound and forgets the parts
// already held, so a sequence over the cap passes, or its limit names a smaller size.
it("crossing the cheap bound partway counts the parts already held", () => {
  const max = 80 * 1024 * 1024, first = '{"t":"res","id":7,"ok":"' + "é".repeat(1000);
  const firstBytes = new TextEncoder().encode(first).length;
  const reassembler = createReassembler();
  expect(reassembler.accept({ t: "part", of: 1, id: 7, index: 0, count: 2, chunk: first })).toBeUndefined();
  expect(() => reassembler.accept({ t: "part", of: 1, id: 7, index: 1, count: 2, chunk: "x".repeat(max + 1 - firstBytes) }))
    .toThrow(expect.objectContaining({ error: expect.objectContaining({ wire: expect.objectContaining({ limit: { name: "max_reassembled_bytes", max, actual: max + 1 } }) }) }));
});

// Defect: the cheap bound is taken for the size, refusing a frame whose UTF-16 length times 3 passes
// the cap while its UTF-8 size does not.
it("past the cheap bound, a frame within the cap is counted exactly and accepted", () => {
  const max = 80 * 1024 * 1024, prefix = '{"t":"res","id":7,"ok":"';
  const value = "x".repeat(Math.ceil(max / 3));
  const text = `${prefix}${value}"}`;
  const reassembler = createReassembler();
  expect(reassembler.accept({ t: "part", of: 1, id: 7, index: 0, count: 2, chunk: text.slice(0, 1000) })).toBeUndefined();
  expect(reassembler.accept({ t: "part", of: 1, id: 7, index: 1, count: 2, chunk: text.slice(1000) })).toEqual({ t: "res", id: 7, ok: value });
});
