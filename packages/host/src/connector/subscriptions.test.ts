import { describe, expect, it } from "vitest";
import { setup, flush, Clock, welcome } from "./socket.testHelpers";
import type { FakeSocket } from "./socket.testHelpers";
import { encodeInput } from "./binary";

const subFrame = (socket: FakeSocket, topic = "machines") => socket.frames().filter(frame => frame.t === "sub" && frame.topic === topic).at(-1)!;
function output(id: number, offset: number, bytes: number[], replay = false) {
  const data = new ArrayBuffer((replay ? 9 : 17) + bytes.length);
  const view = new DataView(data); view.setUint8(0, replay ? 2 : 1); view.setBigUint64(1, BigInt(id), true);
  if (!replay) view.setBigUint64(9, BigInt(offset), true);
  new Uint8Array(data, replay ? 9 : 17).set(bytes); return data;
}

describe("connector subscriptions", () => {
  it("single_drain_preserves_order under throttled timers", async () => {
    const clock = new Clock(); let scheduled = 0, drains = 0;
    const { connector, open } = setup({ scheduler: {
      setTimeout(fn, ms) {
        if (ms === 0) scheduled++;
        // Synthetic background throttling holds all zero-delay deliveries for one tick.
        return clock.scheduler.setTimeout(() => { if (ms === 0) drains++; fn(); }, ms === 0 ? 1000 : ms);
      }, clearTimeout: clock.scheduler.clearTimeout,
    } });
    try {
      const socket = await open(); const seen: Array<number | string> = [];
      for (const name of ["first", "second"]) connector.subscribe("machines", {}, {
        snapshot: (_, cursor) => seen.push(Number(cursor)), event: (_, cursor) => seen.push(Number(cursor)), end: () => seen.push(`${name} ended`),
      });
      const ids = socket.frames().filter(frame => frame.t === "sub" && frame.topic === "machines").map(frame => frame.id);
      for (let index = 0; index < 10000; index++) socket.frame({ t: index < 2 ? "snap" : "evt", id: ids[index % 2], cursor: String(index), data: [] });
      socket.frame({ t: "end", id: ids[0], reason: "shutdown" });
      socket.frame({ t: "evt", id: ids[1], cursor: "10000", data: [] });
      socket.frame({ t: "end", id: ids[1], reason: "shutdown" });
      expect(seen).toEqual([]); expect(scheduled).toBe(1);
      clock.advance(1000);
      expect(seen).toEqual([...Array.from({ length: 10000 }, (_, index) => index), "first ended", 10000, "second ended"]);
      expect(drains).toBe(1);
    } finally { connector.close(); }
  });
  it("holds subscriptions until welcome and delivers snapshot, events, end asynchronously in order", async () => {
    const { connector, sockets, clock, open } = setup(); const seen: unknown[] = [];
    connector.subscribe("machines", {}, { snapshot: (_, cursor) => seen.push(cursor), event: (_, cursor) => seen.push(cursor), end: reason => seen.push(reason) });
    await flush(); expect(sockets[0].frames()).toEqual([]);
    const socket = await open(); const sub = subFrame(socket);
    socket.frame({ t: "snap", id: sub.id, data: [], cursor: "a" });
    socket.frame({ t: "evt", id: sub.id, data: [], cursor: "b" });
    socket.frame({ t: "end", id: sub.id, reason: "shutdown" });
    expect(seen).toEqual([]); clock.advance(); expect(seen).toEqual(["a", "b", "shutdown"]);
    socket.frame({ t: "evt", id: sub.id, data: [], cursor: "c" }); clock.advance(); expect(seen).toHaveLength(3); connector.close();
  });
  it("close sends unsub once, discards queued data and emits just one async end", async () => {
    const { connector, clock, open } = setup(); const socket = await open(); const seen: unknown[] = [];
    const sub = connector.subscribe("machines", {}, { snapshot: value => seen.push(value), event: value => seen.push(value), end: reason => seen.push(reason) });
    const frame = subFrame(socket);
    socket.frame({ t: "snap", id: frame.id, data: [], cursor: "a" });
    sub.close(); sub.close(); sub.restart();
    expect(seen).toEqual([]); expect(socket.frames().filter(frame => frame.t === "unsub")).toEqual([{ t: "unsub", id: frame.id }]);
    socket.frame({ t: "evt", id: frame.id, data: [], cursor: "b" }); clock.advance(); expect(seen).toEqual(["unsubscribed"]); connector.close();
  });
  it("reconnect resumes with the last delivered cursor and gets a fresh snapshot", async () => {
    const { connector, clock, open } = setup(); const socket = await open(); const seen: string[] = [];
    connector.subscribe("machines", {}, { snapshot: (_, cursor) => seen.push(cursor), event: (_, cursor) => seen.push(cursor) }, { env: "remote" });
    const frame = subFrame(socket); expect(frame.env).toBe("remote");
    socket.frame({ t: "snap", id: frame.id, data: [], cursor: "snap" });
    socket.frame({ t: "evt", id: frame.id, data: [], cursor: "last" }); clock.advance();
    socket.frame({ t: "evt", id: frame.id, data: [], cursor: "undelivered" }); socket.drop(); clock.advance(250);
    const replacement = await open(); const resumed = subFrame(replacement);
    expect(resumed).toMatchObject({ cursor: "last", env: "remote" }); expect(resumed.id).not.toBe(frame.id);
    replacement.frame({ t: "snap", id: resumed.id, data: [], cursor: "new" }); clock.advance(); expect(seen).toEqual(["snap", "last", "new"]); connector.close();
  });
  it("a reconnect reopens the subscriptions marked first before every other, each group in the order it was opened", async () => {
    const { connector, clock, open } = setup(); const socket = await open();
    const handlers = { snapshot() {}, event() {} };
    connector.subscribe("machines", {}, handlers);
    connector.subscribe("session", { sessionId: "on-screen" }, handlers, { first: true });
    connector.subscribe("settings", {}, handlers);
    connector.subscribe("projects", {}, handlers, { first: true });
    connector.subscribe("sessions.list", { projectId: "p" }, handlers, { first: true });
    const topics = (target: FakeSocket) => target.frames().filter(frame => frame.t === "sub").map(frame => frame.topic);
    expect(topics(socket)).toEqual(["client.requests", "machines", "session", "settings", "projects", "sessions.list"]);
    socket.drop(); clock.advance(250);
    const replacement = await open();
    expect(topics(replacement)).toEqual(["session", "projects", "sessions.list", "client.requests", "machines", "settings"]);
    expect(replacement.frames().some(frame => "first" in frame)).toBe(false);
    connector.close();
  });
  it("silently reopens overflow from resumeCursor and gap without one, and restart clears cursor", async () => {
    const { connector, clock, open } = setup(); const socket = await open(); const ended: string[] = [];
    const subscription = connector.subscribe("machines", {}, { snapshot() {}, event() {}, end: reason => ended.push(reason) }, { cursor: "start" });
    let frame = subFrame(socket);
    socket.frame({ t: "end", id: frame.id, reason: "overflow", resumeCursor: "resume" }); clock.advance();
    frame = subFrame(socket); expect(frame.cursor).toBe("resume");
    socket.frame({ t: "end", id: frame.id, reason: "gap", resumeCursor: "ignored" }); clock.advance();
    frame = subFrame(socket); expect(frame).not.toHaveProperty("cursor");
    socket.frame({ t: "snap", id: frame.id, data: [], cursor: "value" }); clock.advance(); subscription.restart();
    expect(subFrame(socket)).not.toHaveProperty("cursor"); expect(ended).toEqual([]); connector.close();
  });
  it("bye shutdown reconnects rather than ending live subscriptions", async () => {
    const { connector, clock, open } = setup(); const socket = await open(); const ended: string[] = [];
    connector.subscribe("machines", {}, { snapshot() {}, event() {}, end: reason => ended.push(reason) });
    const frame = subFrame(socket); socket.frame({ t: "snap", id: frame.id, data: [], cursor: "last" }); clock.advance();
    socket.frame({ t: "bye", reason: "shutdown", message: "stopping", supported: [1] }); clock.advance(250);
    const replacement = await open(); expect(subFrame(replacement).cursor).toBe("last"); expect(ended).toEqual([]); connector.close();
  });
  it("an explicit shutdown end stays final even if the socket drops before asynchronous delivery", async () => {
    const { connector, clock, open } = setup(); const socket = await open(); const ended: string[] = [];
    connector.subscribe("machines", {}, { snapshot() {}, event() {}, end: reason => ended.push(reason) });
    socket.frame({ t: "end", id: subFrame(socket).id, reason: "shutdown" }); socket.drop(); clock.advance(250);
    const replacement = await open(); expect(ended).toEqual(["shutdown"]); expect(subFrame(replacement)).toBeUndefined(); connector.close();
  });
  it("parses binary offsets little-endian, encodes input and reply byte-for-byte, and resumes after output", async () => {
    const { connector, clock, open } = setup(); const socket = await open(); const seen: unknown[] = [];
    const subscription = connector.subscribe("terminal", { terminalId: "t" }, {
      snapshot() {}, event() {}, output: (offset, bytes) => seen.push([offset, [...bytes]]), replay: bytes => seen.push([...bytes]),
    });
    const frame = subFrame(socket, "terminal"); const id = frame.id as number;
    socket.frame({ t: "snap", id, data: { cols: 80, rows: 24, truncated: false, end: 513, replayBytes: 2 }, cursor: "remoteBoot.513" });
    socket.onmessage?.({ data: output(id, 0, [65, 66], true) }); socket.onmessage?.({ data: output(id, 513, [67, 68]) });
    expect(seen).toEqual([]); clock.advance(); expect(seen).toEqual([[65, 66], [513, [67, 68]]]);
    subscription.input(new Uint8Array([1, 2]), { seq: 1 }); subscription.input(new Uint8Array([3]), { reply: true });
    const inputs = socket.sent.filter((value): value is ArrayBuffer => value instanceof ArrayBuffer);
    expect([...new Uint8Array(inputs[0])]).toEqual([129, id, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 2]);
    expect([...new Uint8Array(inputs[1])]).toEqual([130, id, 0, 0, 0, 0, 0, 0, 0, 3]);
    socket.drop(); clock.advance(250); const replacement = await open(); expect(subFrame(replacement, "terminal").cursor).toBe("remoteBoot.515"); connector.close();
  });
  it("drops a terminal resume cursor when the replay was incomplete", async () => {
    const { connector, clock, open } = setup(); const socket = await open();
    connector.subscribe("terminal", { terminalId: "t" }, { snapshot() {}, event() {} });
    const frame = subFrame(socket, "terminal");
    socket.frame({ t: "snap", id: frame.id, data: { cols: 80, rows: 24, truncated: false, end: 20, replayBytes: 2 }, cursor: "boot.20" }); clock.advance();
    socket.onmessage?.({ data: output(frame.id as number, 0, [1], true) }); clock.advance(); socket.drop(); clock.advance(250);
    const replacement = await open(); expect(subFrame(replacement, "terminal")).not.toHaveProperty("cursor"); connector.close();
  });
  it("encodes input as the backend's hand-written 0x81 vector", () => {
    // Catches a wrong header layout: BE 46be31e8 server/tests/it/protocol/binary.rs, sub 9, seq 0x105, `ls\r`.
    const frame = encodeInput(9, new TextEncoder().encode("ls\r"), { seq: 0x105 });
    expect([...new Uint8Array(frame)]).toEqual([0x81, 9, 0, 0, 0, 0, 0, 0, 0, 0x05, 0x01, 0, 0, 0, 0, 0, 0, 0x6c, 0x73, 0x0d]);
  });
  it("sends input only once the current subscription has its snapshot, again after a reconnect", async () => {
    // Catches input sent between a sub and its snapshot, which a relay drops with nowhere to report it.
    const { connector, clock, open } = setup(); const socket = await open();
    const sub = connector.subscribe("terminal", { terminalId: "t", inputStream: "s" }, { snapshot() {}, event() {} });
    const binary = (target: typeof socket) => target.sent.filter(value => value instanceof ArrayBuffer).length;
    sub.input(new Uint8Array([1]), { seq: 1 }); expect(binary(socket)).toBe(0);
    socket.frame({ t: "snap", id: subFrame(socket, "terminal").id, data: { cols: 80, rows: 24, truncated: false, end: 0, replayBytes: 0, input: { applied: 0, started: true } }, cursor: "boot.0" });
    sub.input(new Uint8Array([1]), { seq: 1 }); expect(binary(socket)).toBe(0);
    clock.advance(); sub.input(new Uint8Array([1]), { seq: 1 }); expect(binary(socket)).toBe(1);
    socket.drop(); clock.advance(250); const replacement = await open();
    sub.input(new Uint8Array([2]), { seq: 2 }); expect(binary(replacement)).toBe(0);
    connector.close();
  });
  it("accepts 4 MiB input and visibly refuses one byte above the cap", async () => {
    const { connector, clock, open } = setup(); const socket = await open();
    const sub = connector.subscribe("terminal", { terminalId: "t", inputStream: "s" }, { snapshot() {}, event() {} });
    socket.frame({ t: "snap", id: subFrame(socket, "terminal").id, data: { cols: 80, rows: 24, truncated: false, end: 0, replayBytes: 0, input: { applied: 0, started: true } }, cursor: "boot.0" }); clock.advance();
    sub.input(new Uint8Array(4194304), { seq: 1 });
    expect(socket.sent.filter(value => value instanceof ArrayBuffer)).toHaveLength(1);
    expect(() => sub.input(new Uint8Array(4194305), { seq: 2 })).toThrow(expect.objectContaining({ wire: { code: "limit_exceeded", retryable: false, uncertain: false, message: "terminal_write_bytes=4194304, asked for 4194305", limit: { name: "terminal_write_bytes", max: 4194304, actual: 4194305 } } }));
    connector.close();
  });
  it("reopens a subscription over the reassembly cap once and then ends limit_exceeded", async () => {
    const { connector, clock, open } = setup(); const socket = await open(); const ended: string[] = [];
    connector.subscribe("machines", {}, { snapshot() {}, event() {}, end: reason => ended.push(reason) });
    const initial = subFrame(socket); socket.frame({ t: "snap", id: initial.id, data: [], cursor: "last" }); clock.advance();
    const chunk = "x".repeat(4 * 1024 * 1024);
    function oversized(id: unknown, of: number) { for (let index = 0; index < 21; index++) socket.frame({ t: "part", of, id, index, count: 22, chunk }); }
    oversized(initial.id, 1);
    const reopened = subFrame(socket); expect(reopened).toMatchObject({ cursor: "last" }); expect(reopened.id).not.toBe(initial.id);
    expect(ended).toEqual([]); oversized(reopened.id, 2); clock.advance(); expect(ended).toEqual(["limit_exceeded"]); connector.close();
  });
  it("reassembles snapshots and discards partial frames for ended ids", async () => {
    const { connector, clock, open } = setup(); const socket = await open(); const seen: unknown[] = [];
    const subscription = connector.subscribe("machines", {}, { snapshot: value => seen.push(value), event() {} });
    const frame = subFrame(socket);
    socket.frame({ t: "part", of: 1, id: frame.id, index: 0, count: 2, chunk: `{"t":"snap","id":${frame.id},"cursor":"a","data":` });
    socket.frame({ t: "part", of: 1, id: frame.id, index: 1, count: 2, chunk: "[]}" }); clock.advance(); expect(seen).toEqual([[]]);
    subscription.close();
    socket.frame({ t: "part", of: 2, id: frame.id, index: 0, count: 2, chunk: "garbage" }); clock.advance();
    expect(connector.status.kind).toBe("open"); expect(seen).toHaveLength(1); connector.close();
  });
  // Defect: a subscription ended locally by a frame failure keeps its daemon-side slot and stream.
  it("unsubscribes a subscription its broken part sequence ended", async () => {
    const { connector, clock, open } = setup(); const socket = await open(); const ended: string[] = [];
    connector.subscribe("machines", {}, { snapshot() {}, event() {}, end: reason => ended.push(reason) });
    const frame = subFrame(socket);
    socket.frame({ t: "part", of: 1, id: frame.id, index: 0, count: 2, chunk: "{" });
    socket.frame({ t: "part", of: 1, id: frame.id, index: 2, count: 2, chunk: "}" }); clock.advance();
    expect(ended).toEqual(["failed"]);
    expect(socket.frames().at(-1)).toEqual({ t: "unsub", id: frame.id });
    connector.close();
  });
  it("opens a subscription registered by an open-status listener just once", async () => {
    const { connector, open } = setup();
    connector.onStatus(status => { if (status.kind === "open") connector.subscribe("machines", {}, { snapshot() {}, event() {} }); });
    const socket = await open(); expect(socket.frames().filter(frame => frame.t === "sub" && frame.topic === "machines")).toHaveLength(1); connector.close();
  });
  it("have goes out only for a subscription with an unchanged handler and only to a daemon that reads it; a reopen offers the digest last delivered and an unchanged frame reaches unchanged, never snapshot", async () => {
    const capable = { ...welcome, capabilities: [...welcome.capabilities, "value-unchanged-v1"] };
    const { connector, clock, open } = setup(); const socket = await open(capable);
    const seen: unknown[] = [];
    connector.subscribe("settings", {}, { snapshot: (data, _cursor, digest) => seen.push(["snapshot", data, digest]), event: (data, _cursor, digest) => seen.push(["event", data, digest]), unchanged: (cursor, digest) => seen.push(["unchanged", cursor, digest]) }, { have: "saved" });
    connector.subscribe("settings", {}, { snapshot() {}, event() {} }, { have: "never-sent" });
    const settings = (target: FakeSocket) => target.frames().filter(frame => frame.t === "sub" && frame.topic === "settings");
    const [held, plain] = settings(socket);
    expect(held!.have).toBe("saved"); expect(plain).not.toHaveProperty("have");
    socket.frame({ t: "snap", id: held!.id, cursor: "c1", data: { a: 1 }, digest: "d1" });
    socket.frame({ t: "evt", id: held!.id, cursor: "c2", data: { a: 2 }, digest: "d2" }); clock.advance();
    socket.drop(); clock.advance(250);
    const replacement = await open(capable);
    const [resumed] = settings(replacement);
    expect(resumed!.have).toBe("d2");
    replacement.frame({ t: "snap", id: resumed!.id, cursor: "c3", data: null, digest: "d2", unchanged: true }); clock.advance();
    expect(seen).toEqual([["snapshot", { a: 1 }, "d1"], ["event", { a: 2 }, "d2"], ["unchanged", "c3", "d2"]]);
    replacement.drop(); clock.advance(5_000);
    const older = await open();
    expect(older).not.toBe(replacement);
    expect(settings(older)[0]).not.toHaveProperty("have");
    connector.close();
  });
  it("paramsOnOpen builds the params of every open, the first and each reopen, instead of replaying the first", async () => {
    const { connector, clock, open } = setup(); const socket = await open();
    let opens = 0;
    connector.subscribe("sessions.list", { projectId: "p" }, { snapshot() {}, event() {} }, { paramsOnOpen: () => ({ projectId: "p", known: [{ id: `held-${++opens}`, revision: 1 }] }) });
    const list = (target: FakeSocket) => target.frames().find(frame => frame.t === "sub" && frame.topic === "sessions.list")!;
    expect(list(socket).params).toEqual({ projectId: "p", known: [{ id: "held-1", revision: 1 }] });
    socket.drop(); clock.advance(250);
    expect(list(await open()).params).toEqual({ projectId: "p", known: [{ id: "held-2", revision: 1 }] });
    connector.close();
  });
  it("reopens subscriptions in four priority tiers and descending rank within a tier without sending priority or rank on the wire", async () => {
    const { connector, clock, open } = setup(); const socket = await open();
    const handlers = { snapshot() {}, event() {} };
    let olderRank = 100;
    let newerRank = 500;
    connector.subscribe("settings", {}, handlers, { priority: 3 });
    connector.subscribe("machines", {}, handlers);
    connector.subscribe("sessions.list", { projectId: "older" }, handlers, { priority: 1, rank: () => olderRank });
    connector.subscribe("sessions.list", { projectId: "newer" }, handlers, { priority: 1, rank: () => newerRank });
    connector.subscribe("projects", {}, handlers, { priority: 1, rank: () => Number.MAX_SAFE_INTEGER });
    connector.subscribe("session", { sessionId: "active" }, handlers, { priority: 0 });
    socket.drop(); clock.advance(250);
    const replacement = await open();
    const subs = replacement.frames().filter(frame => frame.t === "sub");
    expect(subs.map(frame => frame.topic === "sessions.list" ? `${frame.topic}:${(frame.params as { projectId: string }).projectId}` : frame.topic)).toEqual([
      "session", "projects", "sessions.list:newer", "sessions.list:older", "client.requests", "machines", "settings",
    ]);
    expect(subs.some(frame => "priority" in frame || "rank" in frame || "first" in frame)).toBe(false);
    olderRank = 900;
    newerRank = 200;
    replacement.drop(); clock.advance(500);
    const third = await open();
    const thirdLists = third.frames().filter(frame => frame.t === "sub" && frame.topic === "sessions.list").map(frame => (frame.params as { projectId: string }).projectId);
    expect(thirdLists).toEqual(["older", "newer"]);
    connector.close();
  });
  it("drains higher-priority deliveries first and yields remaining callbacks once the 8 ms frame budget elapses", async () => {
    const clock = new Clock();
    let ticks = 0;
    const { connector, open } = setup({
      deliveryBudgetMs: 8,
      scheduler: {
        now: () => clock.now,
        setTimeout(fn, ms) {
          return clock.scheduler.setTimeout(() => { if (ms === 0) ticks++; fn(); }, ms);
        },
        clearTimeout: clock.scheduler.clearTimeout,
      },
    });
    try {
      const socket = await open();
      const seen: string[] = [];
      connector.subscribe("machines", {}, {
        snapshot: (_, cursor) => { seen.push(`p2:${cursor}`); clock.now += 5; },
        event: (_, cursor) => { seen.push(`p2:${cursor}`); clock.now += 5; },
      }, { priority: 2 });
      connector.subscribe("session", { sessionId: "s" }, {
        snapshot: (_, cursor) => { seen.push(`p0:${cursor}`); clock.now += 5; },
        event: (_, cursor) => { seen.push(`p0:${cursor}`); clock.now += 5; },
      }, { priority: 0 });
      const lowId = subFrame(socket, "machines").id;
      const highId = subFrame(socket, "session").id;
      socket.frame({ t: "snap", id: lowId, cursor: "1", data: [] });
      socket.frame({ t: "evt", id: lowId, cursor: "2", data: [] });
      socket.frame({ t: "snap", id: highId, cursor: "a", data: { kind: "unchanged", revision: 1 } });
      socket.frame({ t: "evt", id: highId, cursor: "b", data: { kind: "unchanged", revision: 1 } });
      clock.advance(0);
      expect(seen).toEqual(["p0:a", "p0:b"]);
      expect(ticks).toBe(1);
      clock.advance(20);
      expect(seen).toEqual(["p0:a", "p0:b", "p2:1", "p2:2"]);
      expect(ticks).toBe(2);
    } finally { connector.close(); }
  });
});
