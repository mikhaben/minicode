import { expect, it } from "vitest";
import type { TerminalEvent, TerminalSnapshot, TerminalSummary } from "@minicode/protocol";
import { createMockHost, createManualScheduler } from "./index";
import { createWireValidator } from "./validate.testHelpers";
import { WORLD } from "./world";

it("delivers the published terminal list before a create response", async () => {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "empty", scheduler });
  let listed = false;
  const sub = host.subscribe("terminals", {}, { snapshot(value) { listed = value.terminals.length > 0; }, event() { listed = true; } });
  const creating = host.call("terminals.create", { cwd: "/Users/demo", cols: 80, rows: 24 });
  await Promise.resolve(); scheduler.advance(0);
  await creating;
  expect(listed).toBe(true);
  sub.close();
});

async function fixture() {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() });
  const creating = host.call("terminals.create", { cwd: WORLD.demo[0].cwd, cols: 80, rows: 24 }, { commandId: "shell" });
  await Promise.resolve(); scheduler.advance(0);
  const { terminalId } = await creating;
  const trace: ({ kind: "snapshot"; value: TerminalSnapshot } | { kind: "event"; value: TerminalEvent } | { kind: "replay"; bytes: Uint8Array } | { kind: "output"; offset: number; bytes: Uint8Array })[] = [];
  const ends: string[] = [];
  const subscription = host.subscribe("terminal", { terminalId, inputStream: "mock-stream" }, {
    snapshot(value) { trace.push({ kind: "snapshot", value }); },
    event(value) { trace.push({ kind: "event", value }); },
    replay(bytes) { trace.push({ kind: "replay", bytes }); },
    output(offset, bytes) { trace.push({ kind: "output", offset, bytes }); },
    end(reason) { ends.push(reason); },
  });
  scheduler.advance(0);
  let seq = 0;
  const type = (bytes: Uint8Array) => subscription.input(bytes, { seq: ++seq });
  return { scheduler, host, terminalId, subscription, type, trace, ends };
}
const encode = (text: string) => new TextEncoder().encode(text);

it("scopes terminal lists, status, resize, kill and attach to their app", async () => {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: "empty", scheduler, validate: createWireValidator() });
  const creating = host.call("terminals.create", { app: "minibot", cwd: "/synthetic", cols: 80, rows: 24 });
  await Promise.resolve(); scheduler.advance(0);
  const { terminalId } = await creating;
  let own: TerminalSummary[] = [], other: TerminalSummary[] = [];
  const a = host.subscribe("terminals", { app: "minibot" }, { snapshot(value) { own = value.terminals; }, event(value) { own = value.terminals; } });
  const b = host.subscribe("terminals", {}, { snapshot(value) { other = value.terminals; }, event(value) { other = value.terminals; } });
  scheduler.advance(0);
  expect(own.map(item => item.terminalId)).toEqual([terminalId]);
  expect(other).toEqual([]);
  await expect(host.call("terminals.status", { terminalId })).rejects.toMatchObject({ wire: { code: "not_found" } });
  await expect(host.call("terminals.resize", { terminalId, cols: 90, rows: 30 })).rejects.toMatchObject({ wire: { code: "not_found" } });
  await expect(host.call("terminals.kill", { terminalId })).resolves.toEqual({ reason: "unknown_terminal" });
  const ended: string[] = [];
  const c = host.subscribe("terminal", { terminalId }, { snapshot() {}, event() {}, end(reason) { ended.push(reason); } });
  scheduler.advance(0);
  expect(ended).toEqual(["not_found"]);
  await expect(host.call("terminals.status", { terminalId, app: "minibot" })).resolves.toMatchObject({ running: true });
  await host.call("terminals.resize", { terminalId, app: "minibot", cols: 90, rows: 30 });
  scheduler.advance(0);
  expect(own[0].cols).toBe(90); expect(other).toEqual([]);
  a.close(); b.close(); c.close();
});

it("publishes a terminal before answering its create and caps running shells at 32", async () => {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: "empty", scheduler });
  const order: string[] = [];
  host.subscribe("terminals", {}, { snapshot() {}, event() { order.push("listed"); } }); scheduler.advance(0);
  const first = host.call("terminals.create", { cwd: "/Users/demo", cols: 80, rows: 24 }).then(value => { order.push("answered"); return value; });
  await Promise.resolve(); scheduler.advance(0); await first;
  expect(order).toEqual(["listed", "answered"]);
  for (let i = 1; i < 32; i++) {
    const next = host.call("terminals.create", { cwd: "/Users/demo", cols: 80, rows: 24 });
    await Promise.resolve(); scheduler.advance(0); await next;
  }
  await expect(host.call("terminals.create", { cwd: "/Users/demo", cols: 80, rows: 24 })).rejects.toMatchObject({ wire: { code: "limit_exceeded", limit: { name: "terminals_running", max: 32, actual: 33 } } });
});
function text(trace: Awaited<ReturnType<typeof fixture>>["trace"]) {
  return trace.filter(item => item.kind === "output").map(item => new TextDecoder().decode(item.bytes)).join("");
}

it("replays before contiguous live output and sends exit after the final byte, retaining its summary", async () => {
  const f = await fixture();
  expect(f.trace.map(item => item.kind)).toEqual(["snapshot", "replay"]);
  const snapshot = f.trace[0]; if (snapshot.kind !== "snapshot") throw new Error("Expected snapshot");
  const replay = f.trace[1]; if (replay.kind !== "replay") throw new Error("Expected replay");
  expect(replay.bytes.length).toBe(snapshot.value.replayBytes);
  let terminals: TerminalSummary[] = [];
  f.host.subscribe("terminals", {}, { snapshot(value) { terminals = value.terminals; }, event(value) { terminals = value.terminals; } });
  f.scheduler.advance(0);
  for (const line of ["pwd\r", "ls\r", "echo hi\r", "wat\r", "exit\r"]) { f.type(encode(line)); f.scheduler.advance(0); }
  let offset = snapshot.value.end;
  for (const item of f.trace) if (item.kind === "output") { expect(item.offset).toBe(offset); offset += item.bytes.length; }
  expect(text(f.trace)).toContain(`${WORLD.demo[0].cwd}\r\n`);
  expect(text(f.trace)).toContain("\u001b[34msrc/");
  expect(text(f.trace)).toContain("hi\r\n");
  expect(text(f.trace)).toContain("mock shell: command not found: wat\r\n");
  expect(f.trace.at(-1)).toEqual({ kind: "event", value: { exit: { code: 0, signal: null } } });
  expect(f.trace.filter(item => item.kind === "event" && item.value.inputAck).map(item => item.kind === "event" && item.value.inputAck)).toEqual([1, 2, 3, 4, 5].map(seq => ({ seq, applied: seq })));
  expect(terminals.find(item => item.terminalId === f.terminalId)?.running).toBe(false);
  expect(f.ends).toEqual([]);
  await f.host.call("terminals.kill", { terminalId: f.terminalId }); f.scheduler.advance(0);
  expect(terminals.some(item => item.terminalId === f.terminalId)).toBe(false);
});

it("refuses oversized input with its exact cap and actual bytes without closing the subscription", async () => {
  const f = await fixture(), actual = 4194305;
  f.subscription.input(new Uint8Array(actual), { seq: 1 }); f.scheduler.advance(0);
  expect(f.trace.at(-1)).toMatchObject({ kind: "event", value: { inputRefused: { code: "limit_exceeded", limit: { name: "terminal_write_bytes", max: 4194304, actual }, message: "terminal_write_bytes=4194304, asked for 4194305" } } });
  expect(f.ends).toEqual([]);
  f.type(encode("echo alive\r")); f.scheduler.advance(0);
  expect(text(f.trace)).toContain("alive\r\n");
});

it("resize publishes the new dimensions; kill reports unknown and already stopping, then exits", async () => {
  const f = await fixture();
  expect(await f.host.call("terminals.resize", { terminalId: f.terminalId, cols: 101, rows: 37 })).toMatchObject({ cols: 101, rows: 37 });
  expect(await f.host.call("terminals.status", { terminalId: f.terminalId })).toEqual({ running: true, foregroundProcess: null });
  expect(await f.host.call("terminals.kill", { terminalId: "missing" })).toEqual({ reason: "unknown_terminal" });
  expect(await f.host.call("terminals.kill", { terminalId: f.terminalId })).toEqual({});
  expect(await f.host.call("terminals.kill", { terminalId: f.terminalId })).toEqual({ reason: "already_stopping" });
  f.scheduler.advance(0);
  expect(await f.host.call("terminals.status", { terminalId: f.terminalId })).toEqual({ running: false, foregroundProcess: null });
  await expect(f.host.call("terminals.resize", { terminalId: f.terminalId, cols: 80, rows: 24 })).rejects.toMatchObject({ wire: { code: "not_found" } });
});

it("an invalid cursor reopens with a reset snapshot and complete replay; split UTF-8 survives input", async () => {
  const f = await fixture();
  const bytes = encode("echo café\r");
  f.type(bytes.slice(0, bytes.length - 2)); f.type(bytes.slice(bytes.length - 2)); f.scheduler.advance(0);
  expect(text(f.trace)).toContain("café\r\n");
  const seen: string[] = [];
  f.host.subscribe("terminal", { terminalId: f.terminalId }, { snapshot() { seen.push("snapshot"); }, replay(bytes) { seen.push(new TextDecoder().decode(bytes)); }, event() {} }, { cursor: "old-boot.0" });
  f.scheduler.advance(0);
  expect(seen[0]).toBe("snapshot"); expect(seen[1]).toContain("café\r\n");
});

it("answers sequenced input like the daemon's ledger: once, in order, and refuses what the daemon refuses", async () => {
  // Catches a mock that applies a resent unit twice, applies past a gap, or lets a stream-less watcher type.
  const f = await fixture();
  const snapshot = f.trace[0]; if (snapshot.kind !== "snapshot") throw new Error("Expected snapshot");
  expect(snapshot.value.input).toEqual({ applied: 0, started: true });
  const answers = () => f.trace.flatMap(item => item.kind === "event" && (item.value.inputAck || item.value.inputRefused) ? [{ ...item.value.inputAck, reason: item.value.inputRefused?.reason ?? item.value.inputRefused?.code }] : []);
  f.subscription.input(encode("echo one\r"), { seq: 1 }); f.subscription.input(encode("echo one\r"), { seq: 1 });
  f.subscription.input(encode("echo three\r"), { seq: 3 }); f.subscription.input(encode("x"), { seq: 0 }); f.scheduler.advance(0);
  expect(answers()).toEqual([{ seq: 1, applied: 1, reason: undefined }, { seq: 1, applied: 1, reason: undefined }, { seq: 3, applied: 1, reason: "input_gap" }, { reason: "input_sequence_invalid" }]);
  expect(text(f.trace).match(/echo one/g)).toHaveLength(1);
  expect(text(f.trace)).not.toContain("three");
  let watcher: TerminalEvent | undefined, again: TerminalSnapshot | undefined;
  const watch = f.host.subscribe("terminal", { terminalId: f.terminalId }, { snapshot() {}, event(value) { watcher = value; } });
  const resumed = f.host.subscribe("terminal", { terminalId: f.terminalId, inputStream: "mock-stream" }, { snapshot(value) { again = value; }, event() {} });
  f.scheduler.advance(0); watch.input(encode("ls\r"), { seq: 1 }); f.scheduler.advance(0);
  expect(watcher).toMatchObject({ inputRefused: { code: "bad_request", reason: "input_stream_required" } });
  expect(again?.input).toEqual({ applied: 1, started: false });
  watch.close(); resumed.close();
});

it("fails a subscription whose stream id is empty or over 64 bytes, as the daemon does (schema validation off, as in the dev server)", async () => {
  // Catches a mock that accepts stream ids the daemon refuses, so the dev server would hide the failure.
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: "demo", scheduler }), failures: unknown[] = [];
  for (const inputStream of ["", "é".repeat(33)])
    host.subscribe("terminal", { terminalId: "terminal-demo", inputStream }, { snapshot() {}, event() {}, error: wire => failures.push(wire), end: reason => failures.push(reason) });
  scheduler.advance(0); scheduler.advance(0);
  expect(failures).toEqual([
    expect.objectContaining({ code: "bad_request", reason: "invalid_input_stream" }), "failed",
    expect.objectContaining({ code: "limit_exceeded", limit: { name: "terminal_input_stream_bytes", max: 64, actual: 66 } }), "failed",
  ]);
});

it("forgets the least recently used idle stream past 1024 and fails when all 1024 are held", async () => {
  // Catches a mock that never forgets (the forgotten-stream path is unreachable in the dev server) or forgets a held stream.
  const f = await fixture(), held: { close(): void }[] = [], ends: string[] = [];
  for (let i = 1; i < 1024; i++) held.push(f.host.subscribe("terminal", { terminalId: f.terminalId, inputStream: `s${i}` }, { snapshot() {}, event() {} }));
  f.scheduler.advance(0);
  f.host.subscribe("terminal", { terminalId: f.terminalId, inputStream: "one-too-many" }, { snapshot() {}, event() {}, end: reason => ends.push(reason) });
  f.scheduler.advance(0); f.scheduler.advance(0);
  expect(ends).toEqual(["failed"]);
  held[0].close();
  let started: boolean | undefined;
  f.host.subscribe("terminal", { terminalId: f.terminalId, inputStream: "newcomer" }, { snapshot(value) { started = value.input?.started; }, event() {} });
  f.host.subscribe("terminal", { terminalId: f.terminalId, inputStream: "s1" }, { snapshot(value) { started = started && value.input?.started; }, event() {} });
  f.scheduler.advance(0);
  expect(started).toBe(true);
});
