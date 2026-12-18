import { expect, it } from "vitest";
import type { TerminalEvent } from "@minicode/protocol";
import { setup, type FakeSocket } from "./connector/socket.testHelpers";
import { createTerminalInputs, TERMINAL_INPUT_RETRY_MS, type TerminalInputLoss } from "./terminalInput";

const encode = (text: string) => new TextEncoder().encode(text);

/** The real connector over fake sockets, with a fake daemon that keeps the terminal's per-stream ledger. */
function harness() {
  const { connector, clock, open } = setup();
  let minted = 0;
  const inputs = createTerminalInputs({ scheduler: clock.scheduler, streamId: () => `stream-${++minted}` });
  const lost: TerminalInputLoss[] = [], events: TerminalEvent[] = [], ends: string[] = [], order: string[] = [];
  const handlers = {
    snapshot: () => order.push("snapshot"), event: (event: TerminalEvent) => events.push(event), end: (reason: string) => ends.push(reason),
    replay: () => order.push("replay"), lost: (loss: TerminalInputLoss) => { lost.push(loss); order.push(`lost ${loss.fate}`); },
  };
  const subscribe = (terminalId = "t") => inputs.subscribe(undefined, { terminalId }, (params, wrapped) => connector.subscribe("terminal", params, wrapped), handlers);
  const ledger = new Map<string, number>();
  let shell = "";
  const read = new WeakMap<FakeSocket, number>();
  const subs = (socket: FakeSocket) => socket.frames().filter(frame => frame.t === "sub" && frame.topic === "terminal") as { id: number; params: { inputStream?: string } }[];
  const latest = (socket: FakeSocket) => subs(socket).at(-1)!;
  function snapshot(socket: FakeSocket, replayBytes = 0) {
    const { id, params: { inputStream } } = latest(socket);
    const started = !ledger.has(inputStream!);
    if (started) ledger.set(inputStream!, 0);
    socket.frame({ t: "snap", id, cursor: "boot.0", data: { cols: 80, rows: 24, truncated: false, end: 0, replayBytes, input: { applied: ledger.get(inputStream!), started } } });
    clock.advance();
  }
  function frames(socket: FakeSocket) {
    const binary = socket.sent.filter((value): value is ArrayBuffer => value instanceof ArrayBuffer);
    const fresh = binary.slice(read.get(socket) ?? 0);
    read.set(socket, binary.length);
    return fresh.map(data => {
      const view = new DataView(data), kind = view.getUint8(0), sub = Number(view.getBigUint64(1, true));
      return kind === 0x81 ? { kind, sub, seq: Number(view.getBigUint64(9, true)), text: new TextDecoder().decode(new Uint8Array(data, 17)) } : { kind, sub, seq: 0, text: new TextDecoder().decode(new Uint8Array(data, 9)) };
    });
  }
  /** Applies every new unit like BE ledger.rs; `answer: false` loses the answers with the socket. */
  function apply(socket: FakeSocket, options: { answer?: boolean } = {}) {
    const units = frames(socket);
    for (const unit of units) {
      const stream = subs(socket).find(sub => sub.id === unit.sub)!.params.inputStream!;
      const applied = ledger.get(stream)!;
      let data: TerminalEvent = { inputAck: { seq: unit.seq, applied } };
      if (unit.seq === applied + 1) { ledger.set(stream, unit.seq); shell += unit.text; data = { inputAck: { seq: unit.seq, applied: unit.seq } }; }
      else if (unit.seq > applied + 1) data.inputRefused = { code: "conflict", reason: "input_gap", message: "gap", retryable: false, uncertain: false };
      if (options.answer !== false) socket.frame({ t: "evt", id: unit.sub, cursor: "boot.0", data });
    }
    clock.advance();
    return units;
  }
  async function reconnect(socket: FakeSocket) { socket.drop(); clock.advance(250); return open(); }
  return { connector, clock, open, inputs, subscribe, snapshot, apply, frames, reconnect, ledger, lost, events, ends, order, subs, shell: () => shell };
}

it("delivers input typed while the connection is down exactly once after the reconnect", async () => {
  // Catches the reported bug: keystrokes typed while the socket is down were dropped.
  const h = harness(); const socket = await h.open();
  const terminal = h.subscribe(); h.snapshot(socket);
  terminal.write(encode("a")); h.apply(socket);
  socket.drop(); h.clock.advance();
  terminal.write(encode("b")); terminal.write(encode("c"));
  h.clock.advance(250); const next = await h.open();
  expect(h.frames(next)).toEqual([]);
  h.snapshot(next);
  expect(h.apply(next).map(unit => unit.seq)).toEqual([2, 3]);
  expect(h.shell()).toBe("abc");
  expect(h.lost).toEqual([]);
  h.connector.close();
});

it("does not resend units a reconnect snapshot says were applied, though their answers were lost", async () => {
  // Catches an outbox that keeps units past the snapshot's applied and resends what already reached the shell.
  const h = harness(); const socket = await h.open();
  const terminal = h.subscribe(); h.snapshot(socket);
  terminal.write(encode("ls")); terminal.write(encode("\r"));
  h.apply(socket, { answer: false });
  const next = await h.reconnect(socket); h.snapshot(next);
  expect(h.frames(next)).toEqual([]);
  terminal.write(encode("x"));
  expect(h.apply(next).map(unit => unit.seq)).toEqual([3]);
  expect(h.shell()).toBe("ls\rx");
  h.connector.close();
});

it("resends, under its own sequence, the unit a reconnect snapshot does not cover", async () => {
  // Catches renumbering on resend (a unit applied under two sequences) and a resend that skips the uncovered unit.
  const h = harness(); const socket = await h.open();
  const terminal = h.subscribe(); h.snapshot(socket);
  terminal.write(encode("a")); h.apply(socket, { answer: false });
  terminal.write(encode("b")); h.frames(socket);
  const next = await h.reconnect(socket);
  h.snapshot(next);
  expect(h.apply(next).map(unit => unit.seq)).toEqual([2]);
  expect(h.shell()).toBe("ab");
  h.connector.close();
});

it("names one stream per terminal for the process, across remounts, so a duplicate resend is applied once", async () => {
  // Catches a stream minted per view: a remount's resend would then be a new stream and apply twice.
  const h = harness(); const socket = await h.open();
  const first = h.subscribe(); h.snapshot(socket);
  first.write(encode("a")); first.close();
  const again = h.subscribe(); h.snapshot(socket);
  const other = h.subscribe("other"); h.snapshot(socket);
  expect(h.subs(socket).map(sub => sub.params.inputStream)).toEqual(["stream-1", "stream-1", "stream-2"]);
  expect(h.apply(socket).map(unit => unit.seq)).toEqual([1, 1]);
  again.write(encode("b")); h.apply(socket);
  expect(h.shell()).toBe("ab");
  other.close(); again.close(); h.connector.close();
});

it("resends from applied + 1 after a gap, and waits before resending a gap that made no progress", async () => {
  // Catches a gap that leaves units unsent forever, and a tight resend loop while the first unit keeps failing.
  const h = harness(); const socket = await h.open();
  const terminal = h.subscribe(); h.snapshot(socket);
  terminal.write(encode("a")); terminal.write(encode("b")); terminal.write(encode("c"));
  h.frames(socket);
  const id = h.subs(socket).at(-1)!.id;
  const gap = (seq: number, applied: number) => { socket.frame({ t: "evt", id, cursor: "boot.0", data: { inputAck: { seq, applied }, inputRefused: { code: "conflict", reason: "input_gap", message: "gap", retryable: false, uncertain: false } } }); h.clock.advance(); };
  h.ledger.set("stream-1", 1);
  gap(3, 1);
  expect(h.frames(socket).map(unit => unit.seq)).toEqual([2, 3]);
  gap(3, 1);
  expect(h.frames(socket)).toEqual([]);
  h.clock.advance(TERMINAL_INPUT_RETRY_MS);
  expect(h.apply(socket).map(unit => unit.seq)).toEqual([2, 3]);
  expect(h.shell()).toBe("bc");
  h.connector.close();
});

it("holds input after the shell refuses pending bytes and resends it in order after the pause", async () => {
  // Catches resending into a full shell immediately, and new typing overtaking the refused unit.
  const h = harness(); const socket = await h.open();
  const terminal = h.subscribe(); h.snapshot(socket);
  terminal.write(encode("a")); h.frames(socket);
  const id = h.subs(socket).at(-1)!.id;
  socket.frame({ t: "evt", id, cursor: "boot.0", data: { inputAck: { seq: 1, applied: 0 }, inputRefused: { code: "limit_exceeded", message: "terminal_input_pending_bytes=4194304, asked for 4194305", limit: { name: "terminal_input_pending_bytes", max: 4194304, actual: 4194305 }, retryable: false, uncertain: false } } });
  h.clock.advance();
  terminal.write(encode("b"));
  h.clock.advance(TERMINAL_INPUT_RETRY_MS - 1);
  expect(h.frames(socket)).toEqual([]);
  h.clock.advance(1);
  expect(h.apply(socket).map(unit => unit.seq)).toEqual([1, 2]);
  expect(h.shell()).toBe("ab");
  expect(h.events).toEqual([]);
  h.connector.close();
});

it("reports unanswered units as undelivered when the terminal is gone, and resends nothing", async () => {
  // Catches units silently dropped, or kept and resent, after a daemon restart ends the subscription not_found.
  const h = harness(); const socket = await h.open();
  const terminal = h.subscribe(); h.snapshot(socket);
  terminal.write(encode("ab")); h.apply(socket);
  terminal.write(encode("cde")); h.frames(socket);
  socket.frame({ t: "end", id: h.subs(socket).at(-1)!.id, reason: "not_found" }); h.clock.advance();
  expect(h.ends).toEqual(["not_found"]);
  expect(h.lost).toEqual([{ fate: "undelivered", bytes: 3 }]);
  terminal.write(encode("f"));
  expect(h.lost.at(-1)).toEqual({ fate: "undelivered", bytes: 1 });
  expect(h.frames(socket)).toEqual([]);
  h.connector.close();
});

it("reports units as undelivered on a not_found answer after the shell exited", async () => {
  // Catches a not_found answer treated as retryable, which would resend into an exited shell forever.
  const h = harness(); const socket = await h.open();
  const terminal = h.subscribe(); h.snapshot(socket);
  terminal.write(encode("a")); terminal.write(encode("bc")); h.frames(socket);
  socket.frame({ t: "evt", id: h.subs(socket).at(-1)!.id, cursor: "boot.0", data: { inputAck: { seq: 2, applied: 0 }, inputRefused: { code: "not_found", message: "terminal process is not running", retryable: false, uncertain: false } } });
  h.clock.advance(TERMINAL_INPUT_RETRY_MS * 3);
  expect(h.lost).toEqual([{ fate: "undelivered", bytes: 3 }]);
  expect(h.frames(socket)).toEqual([]);
  h.connector.close();
});

it("reports a forgotten stream's units as of unknown fate after the new subscription's replay, then numbers a new stream from 1", async () => {
  // Catches renumbering on a stream the daemon forgot, and a report the replay's reset would erase.
  const h = harness(); const socket = await h.open();
  const terminal = h.subscribe(); h.snapshot(socket);
  terminal.write(encode("a")); h.apply(socket);
  terminal.write(encode("bc"));
  socket.drop(); h.clock.advance(250); const next = await h.open();
  h.ledger.delete("stream-1");
  h.snapshot(next);
  expect(next.frames().some(frame => frame.t === "unsub")).toBe(true);
  expect(h.subs(next).at(-1)!.params.inputStream).toBe("stream-2");
  expect(h.lost).toEqual([]);
  h.snapshot(next, 2);
  next.onmessage?.({ data: replay(h.subs(next).at(-1)!.id, [1, 2]) }); h.clock.advance();
  expect(h.order.slice(-3)).toEqual(["snapshot", "replay", "lost unknown"]);
  expect(h.lost).toEqual([{ fate: "unknown", bytes: 2 }]);
  terminal.write(encode("d"));
  expect(h.apply(next).map(unit => unit.seq)).toEqual([1]);
  expect(h.shell()).toBe("ad");
  h.connector.close();
});

it("refuses typing past 4 MiB of unanswered input with the limit, its value and the ask, and takes it again once answered", async () => {
  // Catches an unbounded outbox, and a refusal that is silent or names no numbers.
  const h = harness(); const socket = await h.open();
  const terminal = h.subscribe(); h.snapshot(socket);
  terminal.write(new Uint8Array(4194303)); terminal.write(encode("a"));
  expect(() => terminal.write(encode("b"))).toThrow(expect.objectContaining({
    message: "Input not sent: the terminal has not confirmed earlier input. terminal_write_bytes=4194304, asked for 4194305",
    wire: expect.objectContaining({ code: "limit_exceeded", limit: { name: "terminal_write_bytes", max: 4194304, actual: 4194305 } }),
  }));
  h.apply(socket);
  terminal.write(encode("b"));
  expect(h.apply(socket).map(unit => unit.seq)).toEqual([3]);
  h.connector.close();
});

it("sends emulator replies only while connected, unsequenced, and never resends them", async () => {
  // Catches a stale reply queued during an outage and written to the shell after the reconnect.
  const h = harness(); const socket = await h.open();
  const terminal = h.subscribe();
  terminal.reply(encode("early"));
  h.snapshot(socket);
  terminal.reply(encode("\u001b]11;rgb:0000/0000/0000\u0007"));
  expect(h.frames(socket)).toEqual([{ kind: 0x82, sub: h.subs(socket).at(-1)!.id, seq: 0, text: "\u001b]11;rgb:0000/0000/0000\u0007" }]);
  socket.drop(); h.clock.advance();
  terminal.reply(encode("stale"));
  h.clock.advance(250); const next = await h.open(); h.snapshot(next);
  expect(h.frames(next)).toEqual([]);
  h.connector.close();
});

it("keeps input answers out of the app's events and passes the shell's exit through", async () => {
  // Catches answers shown as terminal errors, or an exit swallowed along with them.
  const h = harness(); const socket = await h.open();
  const terminal = h.subscribe(); h.snapshot(socket);
  terminal.write(encode("a")); h.apply(socket);
  socket.frame({ t: "evt", id: h.subs(socket).at(-1)!.id, cursor: "boot.1", data: { exit: { code: 0, signal: null } } }); h.clock.advance();
  expect(h.events).toEqual([{ exit: { code: 0, signal: null } }]);
  h.connector.close();
});

function replay(id: number, bytes: number[]) {
  const data = new ArrayBuffer(9 + bytes.length);
  const view = new DataView(data); view.setUint8(0, 2); view.setBigUint64(1, BigInt(id), true);
  new Uint8Array(data, 9).set(bytes); return data;
}
