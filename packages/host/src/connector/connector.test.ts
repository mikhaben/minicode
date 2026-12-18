import { describe, expect, it, vi } from "vitest";
import { METHOD_ATTRS, PROTOCOL_GENERATION } from "@minicode/protocol";
import type { MethodName } from "@minicode/protocol";
import { setup, flush, stubBrowserTimers, welcome } from "./socket.testHelpers";
import * as frames from "./frames";

describe("connector core", () => {
  it("default scheduler calls the global timers as browsers require", async () => {
    stubBrowserTimers();
    const { connector, open } = setup({ scheduler: undefined });
    try {
      await open();
      expect(connector.status.kind).toBe("open");
    } finally { connector.close(); vi.unstubAllGlobals(); }
  });
  it("receipts_pruned_after_settle", async () => {
    const { connector, open } = setup(); const socket = await open();
    try {
      const completed: Promise<unknown>[] = [];
      for (let index = 0; index < 100; index++) {
        const params = { sessionId: "s", text: String(index) }, options = { commandId: `command-${index}` };
        const result = connector.call("sessions.send", params, options); completed.push(result);
        expect(connector.call("sessions.send", params, options)).toBe(result);
        socket.frame({ t: "res", id: socket.frames().at(-1)!.id, ok: {} }); await result;
      }
      for (let index = 0; index < 100; index++) {
        const result = connector.call("sessions.send", { sessionId: "s", text: String(index) }, { commandId: `command-${index}` });
        expect(result).not.toBe(completed[index]);
        socket.frame({ t: "res", id: socket.frames().at(-1)!.id, ok: {} }); await result;
      }
      expect(socket.frames().filter(frame => frame.t === "req")).toHaveLength(200);
      expect(connector.outbox).toEqual([]);
    } finally { connector.close(); }
  });
  it("does not compute a command signature for a read", async () => {
    const { connector, open } = setup(); const socket = await open();
    const signature = vi.spyOn(frames, "stableJSON");
    try {
      const read = connector.call("projects.list", {});
      expect(signature).not.toHaveBeenCalled();
      socket.frame({ t: "res", id: socket.frames().at(-1)!.id, ok: [] }); await read;
      const command = connector.call("sessions.send", { sessionId: "s", text: "hello" }, { commandId: "sig" });
      expect(signature).toHaveBeenCalledWith({ method: "sessions.send", params: { sessionId: "s", text: "hello" } });
      socket.frame({ t: "res", id: socket.frames().at(-1)!.id, ok: {} }); await command;
    } finally { signature.mockRestore(); connector.close(); }
  });
  it("keeps uncertainty for a retryable dropped command but removes it after a definitive retry refusal", async () => {
    const { connector, open, clock } = setup(); const socket = await open();
    try {
      const first = connector.call("sessions.send", { sessionId: "s", text: "hello" }, { commandId: "uncertain" });
      socket.drop(); await expect(first).rejects.toMatchObject({ uncertain: true });
      expect(connector.outbox).toHaveLength(1); clock.advance(250); const replacement = await open();
      const retry = connector.retry("uncertain");
      replacement.frame({ t: "res", id: replacement.frames().at(-1)!.id, err: { code: "forbidden", message: "Refused", retryable: false, uncertain: false } });
      await expect(retry).rejects.toMatchObject({ wire: { code: "forbidden" } });
      expect(connector.outbox).toEqual([]);
      const next = connector.call("sessions.send", { sessionId: "s", text: "different" }, { commandId: "uncertain" });
      replacement.frame({ t: "res", id: replacement.frames().at(-1)!.id, ok: {} }); await next;
    } finally { connector.close(); }
  });
  it("keeps an uncertain command when its queued retry fails locally before being sent", async () => {
    let tries = 0;
    const { connector, open } = setup({ connectInfo: async () => ++tries === 1 ? { url: "wss://paired.test/ws", ticket: "t" } : { reason: "stopped", message: "User stopped" } });
    const socket = await open();
    try {
      const first = connector.call("sessions.send", { sessionId: "s", text: "hello" }, { commandId: "uncertain" });
      socket.drop(); await expect(first).rejects.toMatchObject({ uncertain: true });
      expect(connector.status.kind).toBe("reconnecting");
      const retry = connector.retry("uncertain");
      connector.reconnect();
      await expect(retry).rejects.toMatchObject({ kind: "disconnected" });
      expect(connector.status.kind).toBe("failed");
      expect(connector.outbox.map(entry => entry.commandId)).toEqual(["uncertain"]);
    } finally { connector.close(); }
  });
  // Root E29. Defect: a command left uncertain when a pairing ends is lost, or comes back resent with new params or a new id.
  it("hands uncertain commands to the next connection of the machine, which retries them as sent or discards them", async () => {
    const before = setup(); const socket = await before.open();
    const after = setup();
    try {
      const sent = before.connector.call("sessions.send", { sessionId: "s", text: "hello" }, { commandId: "kept", env: "m1" });
      const queued = before.connector.call("sessions.queue", { sessionId: "s", text: "later" }, { commandId: "dropped", env: "m1" });
      socket.drop();
      await expect(sent).rejects.toMatchObject({ uncertain: true });
      await expect(queued).rejects.toMatchObject({ uncertain: true });
      const left = before.connector.uncertainCommands();
      before.connector.close();
      after.connector.adoptUncertain(left);
      expect(after.connector.outbox.map(entry => [entry.commandId, entry.env])).toEqual([["kept", "m1"], ["dropped", "m1"]]);
      after.connector.discard("dropped", "m1");
      const replacement = await after.open();
      expect(replacement.frames().filter(frame => frame.t === "req")).toEqual([]);
      const retry = after.connector.retry("kept", "m1");
      await flush();
      const resent = replacement.frames().filter(frame => frame.t === "req").at(-1)!;
      expect(resent).toMatchObject({ method: "sessions.send", params: { sessionId: "s", text: "hello" }, commandId: "kept", env: "m1" });
      replacement.frame({ t: "res", id: resent.id, ok: {} }); await retry;
      expect(after.connector.outbox).toEqual([]);
    } finally { before.connector.close(); after.connector.close(); }
  });
  it("welcome_environment_mismatch_fails", async () => {
    const { connector, sockets, clock, dials } = setup({ expectEnvironmentId: "paired-env" });
    await flush(); sockets[0].open(); sockets[0].frame({ t: "welcome", ...welcome, environmentId: "clone-env" });
    expect(connector.status).toEqual({ kind: "failed", reason: "environment_mismatch", message: "expected paired-env, host says clone-env" });
    expect(sockets[0].readyState).toBe(3);
    clock.advance(60_000); await flush(); expect(dials).toHaveLength(1);
    connector.close();
  });
  it("holds boot calls until welcome and sends injected identity and features", async () => {
    const { connector, sockets, dials } = setup();
    const result = connector.call("projects.list", {});
    await flush();
    const socket = sockets[0];
    expect(socket.sent).toEqual([]);
    socket.open();
    expect(socket.frames()).toEqual([{ t: "hello", protocol: PROTOCOL_GENERATION, client: { id: "main:nonce", name: "Minicode", kind: "desktop", app: "minicode" }, features: ["binary", "terminal-v1", "gateway-stream-v1"], dial: { attempt: 1, waitedMs: 0 } }]);
    expect(dials[0]).toEqual({ url: "wss://paired.test/ws", protocols: ["minicode.1", "ticket.ticket-1"] });
    socket.frame({ t: "welcome", ...welcome });
    const req = socket.frames().find(frame => frame.t === "req")!;
    socket.frame({ t: "res", id: req.id, ok: [] });
    await expect(result).resolves.toEqual([]);
    connector.close();
  });
  it("does not replay status and refuses unavailable and socket-only methods locally", async () => {
    const { connector, sockets } = setup();
    const seen: string[] = [];
    connector.onStatus(status => seen.push(status.kind));
    expect(seen).toEqual([]);
    await flush(); sockets[0].open(); sockets[0].frame({ t: "welcome", ...welcome, methods: [] });
    await expect(connector.call("projects.list", {})).rejects.toMatchObject({ wire: { code: "not_found", reason: "unknown_method" } });
    const socketOnly = Object.keys(METHOD_ATTRS).find(name => !METHOD_ATTRS[name as MethodName].webview)! as MethodName;
    await expect(connector.call(socketOnly, {} as never)).rejects.toMatchObject({ wire: { code: "forbidden", reason: "socket_only" } });
    expect(sockets[0].frames().filter(frame => frame.t === "req")).toEqual([]);
    connector.close();
  });
  it("shares duplicate commands, compares stable params, and rejects signatures that differ", async () => {
    const { connector, open } = setup(); const socket = await open();
    const first = connector.call("sessions.send", { sessionId: "s", text: "hello" }, { commandId: "cmd", env: "remote" });
    const second = connector.call("sessions.send", { text: "hello", sessionId: "s" }, { commandId: "cmd", env: "remote" });
    expect(first).toBe(second);
    await expect(connector.call("sessions.send", { sessionId: "s", text: "different" }, { commandId: "cmd", env: "remote" })).rejects.toMatchObject({ wire: { code: "conflict", reason: "command_signature_mismatch" } });
    const reqs = socket.frames().filter(frame => frame.t === "req"); expect(reqs).toHaveLength(1);
    expect(reqs[0]).toMatchObject({ commandId: "cmd", env: "remote" });
    socket.frame({ t: "res", id: reqs[0].id, ok: { commandId: "cmd" } });
    await first; connector.close();
  });
  it("cancels a waiting call and a sent call, sending cancel only after transmission", async () => {
    const { connector, open } = setup();
    const waiting = new AbortController(); const first = connector.call("projects.list", {}, { signal: waiting.signal });
    waiting.abort(); await expect(first).rejects.toMatchObject({ wire: { code: "cancelled" } });
    const socket = await open(); expect(socket.frames().filter(frame => frame.t === "req")).toHaveLength(0);
    const sent = new AbortController(); const second = connector.call("projects.list", {}, { signal: sent.signal });
    const req = socket.frames().find(frame => frame.t === "req")!;
    sent.abort(); await expect(second).rejects.toMatchObject({ wire: { code: "cancelled" } });
    expect(socket.frames().at(-1)).toEqual({ t: "cancel", id: req.id }); connector.close();
  });
  it("lets a duplicate boot command's signal cancel its shared wait", async () => {
    const { connector, open } = setup(); const signal = new AbortController();
    const one = connector.call("sessions.send", { sessionId: "s", text: "hello" }, { commandId: "shared" });
    const two = connector.call("sessions.send", { sessionId: "s", text: "hello" }, { commandId: "shared", signal: signal.signal });
    expect(one).toBe(two); signal.abort();
    const socket = await open();
    expect(socket.frames().filter(frame => frame.t === "req")).toEqual([]);
    await expect(two).rejects.toMatchObject({ wire: { code: "cancelled" } }); connector.close();
  });
  it("marks a dropped command uncertain, does not resend, and retries with its original id and params", async () => {
    const { connector, open, clock, dials } = setup(); const socket = await open();
    const command = connector.call("sessions.send", { sessionId: "s", text: "hello" }, { commandId: "cmd" });
    const read = connector.call("projects.list", {});
    const commandCheck = expect(command).rejects.toMatchObject({ kind: "disconnected", uncertain: true });
    const readCheck = expect(read).rejects.toMatchObject({ kind: "disconnected", uncertain: false });
    socket.drop(); await commandCheck; await readCheck;
    expect(connector.outbox).toMatchObject([{ commandId: "cmd", state: "uncertain" }]);
    clock.advance(250); const replacement = await open();
    expect(dials[1].protocols).toContain("ticket.ticket-2");
    expect(replacement.frames().filter(frame => frame.t === "req")).toHaveLength(0);
    const retried = connector.retry("cmd");
    const req = replacement.frames().find(frame => frame.t === "req")!;
    expect(req).toMatchObject({ commandId: "cmd", params: { sessionId: "s", text: "hello" } });
    replacement.frame({ t: "res", id: req.id, ok: {} }); await retried;
    expect(connector.outbox).toEqual([]);
    await expect(connector.retry("missing")).rejects.toMatchObject({ wire: { code: "not_found" } }); connector.close();
  });
  // Defect: retry resends the first uncertain entry with that id, so an equal id sent to another machine through this connector goes out instead.
  it("retries the uncertain command of the named machine", async () => {
    const { connector, open, clock } = setup(); const socket = await open();
    const params = { sessionId: "s", text: "hello" };
    const home = connector.call("sessions.send", params, { commandId: "same" });
    const ssh = connector.call("sessions.send", params, { commandId: "same", env: "ssh" });
    const uncertain = Promise.all([expect(home).rejects.toMatchObject({ uncertain: true }), expect(ssh).rejects.toMatchObject({ uncertain: true })]);
    socket.drop(); await uncertain;
    expect(connector.outbox).toHaveLength(2);
    clock.advance(250); const replacement = await open();
    const retried = connector.retry("same", "ssh");
    const [req] = replacement.frames().filter(frame => frame.t === "req");
    expect(req).toMatchObject({ commandId: "same", env: "ssh" });
    replacement.frame({ t: "res", id: req.id, ok: {} }); await retried;
    expect(connector.outbox).toEqual([{ commandId: "same", method: "sessions.send", env: undefined, state: "uncertain", error: undefined }]);
    connector.close();
  });
  it("caps exponential backoff and resets only after 60 seconds stable", async () => {
    // Quiet but healthy connections: no liveness probe within the minute each is held.
    const { connector, open, clock } = setup({ probeAfterMs: 120_000 });
    for (const ms of [250, 500, 1000, 2000, 4000, 5000, 5000]) {
      const socket = await open(); socket.drop();
      expect([...clock.tasks.values()].map(task => task.ms)).toEqual([ms]); clock.advance(ms);
    }
    const stable = await open(); clock.advance(59_999); stable.drop();
    expect([...clock.tasks.values()].map(task => task.ms)).toEqual([5000]); clock.advance(5000);
    const next = await open(); clock.advance(60_000); next.drop();
    expect([...clock.tasks.values()].map(task => task.ms)).toEqual([250]); connector.close();
  });
  it("stops dialing on refusal until explicit reconnect", async () => {
    let tries = 0;
    const { connector, clock, open } = setup({ connectInfo: async () => ++tries === 1 ? { reason: "stopped", message: "User stopped" } : { url: "ws://test/ws", ticket: "fresh" } });
    await flush(); expect(connector.status).toEqual({ kind: "failed", reason: "stopped", message: "User stopped" });
    await expect(connector.call("projects.list", {})).rejects.toMatchObject({ kind: "disconnected", uncertain: false });
    clock.advance(100_000); expect(tries).toBe(1);
    connector.reconnect(); await open(); expect(connector.status.kind).toBe("open"); connector.close();
  });
  it("keeps reconnecting after connectInfo rejects and continues the backoff schedule", async () => {
    let tries = 0;
    const { connector, clock, sockets, open } = setup({ connectInfo: async () => {
      tries++;
      if (tries <= 6) throw new Error("Ticket temporarily unavailable");
      return { url: "wss://paired.test/ws", ticket: "fresh" };
    } });
    const statuses: string[] = []; connector.onStatus(status => statuses.push(status.kind));
    for (const ms of [250, 500, 1000, 2000, 4000, 5000]) {
      await flush(); expect(connector.status.kind).toBe("reconnecting");
      expect([...clock.tasks.values()].map(task => task.ms)).toEqual([ms]); clock.advance(ms);
    }
    await open(); expect(tries).toBe(7); expect(sockets).toHaveLength(1);
    expect(statuses).not.toContain("failed"); expect(connector.status.kind).toBe("open"); connector.close();
  });
  it.each(["bye", "welcome", "close"])("stops redialing on a %s protocol mismatch", async kind => {
    const { connector, sockets, clock } = setup(); await flush(); const socket = sockets[0]; socket.open();
    if (kind === "bye") socket.frame({ t: "bye", reason: "protocol_mismatch", message: "Wrong version", supported: [PROTOCOL_GENERATION + 1] });
    else if (kind === "welcome") socket.frame({ t: "welcome", ...welcome, protocol: PROTOCOL_GENERATION + 1 });
    else socket.drop(4426);
    expect(connector.status).toMatchObject({ kind: "failed", reason: "protocol_mismatch" }); clock.advance(100_000); await flush(); expect(sockets).toHaveLength(1); connector.close();
  });
  // Defect: the daemon's raw "speaks protocol N" reaches the user, or the wrong side is told to update.
  it.each([
    ["a newer daemon's bye", (socket: { frame(value: unknown): void }) => socket.frame({ t: "bye", reason: "protocol_mismatch", message: "raw", supported: [PROTOCOL_GENERATION + 1] }), "This app is older than this machine's backend. Install the latest app."],
    ["an older daemon's bye", (socket: { frame(value: unknown): void }) => socket.frame({ t: "bye", reason: "protocol_mismatch", message: "raw", supported: [PROTOCOL_GENERATION - 1] }), "This machine's backend is older than this app. Update the backend on that machine."],
    ["a newer daemon's welcome", (socket: { frame(value: unknown): void }) => socket.frame({ t: "welcome", ...welcome, protocol: PROTOCOL_GENERATION + 1 }), "This app is older than this machine's backend. Install the latest app."],
    ["a close without a bye", (socket: { drop(code: number): void }) => socket.drop(4426), "This app and this machine's backend are incompatible versions. Update both."],
  ] as [string, (socket: never) => void, string][])("%s names what to update", async (_name, refuse, message) => {
    const { connector, sockets } = setup(); await flush(); const socket = sockets[0]; socket.open();
    refuse(socket as never);
    expect(connector.status).toEqual({ kind: "failed", reason: "protocol_mismatch", message }); connector.close();
  });
  it("redials after duplicate-client close and ignores stale socket callbacks", async () => {
    const { connector, open, clock } = setup(); const socket = await open(); const stale = socket.onmessage!;
    socket.drop(4409); clock.advance(250); await open();
    stale({ data: JSON.stringify({ t: "bye", reason: "protocol_mismatch", message: "stale", supported: [2] }) });
    expect(connector.status.kind).toBe("open"); connector.close();
  });
  it("redials after a limit_exceeded bye, which ends one oversized message rather than the pairing", async () => {
    const { connector, open, clock } = setup(); const socket = await open();
    socket.frame({ t: "bye", reason: "limit_exceeded", message: "ws_message_bytes=67108864, asked for 67108865", supported: [1] });
    expect(connector.status.kind).toBe("reconnecting");
    clock.advance(250); await open(); expect(connector.status.kind).toBe("open"); connector.close();
  });
  it.each(["bye", "close"])("stops redialing when revoked by %s", async kind => {
    const { connector, open, sockets, clock } = setup(); const socket = await open();
    if (kind === "bye") socket.frame({ t: "bye", reason: "revoked", message: "Device revoked", supported: [1] });
    else socket.drop(4401);
    expect(connector.status).toMatchObject({ kind: "failed", reason: "unpaired" });
    clock.advance(100_000); await flush(); expect(sockets).toHaveLength(1); connector.close();
  });
  it("reassembles multiplexed parts and isolates an out-of-order request", async () => {
    const { connector, open } = setup(); const socket = await open();
    const good = connector.call("projects.list", {}); const bad = connector.call("projects.list", {});
    const [one, two] = socket.frames().filter(frame => frame.t === "req");
    socket.frame({ t: "part", of: 1, id: one.id, index: 0, count: 2, chunk: `{"t":"res","id":${one.id},"ok":` });
    socket.frame({ t: "part", of: 2, id: two.id, index: 1, count: 2, chunk: "[]}" });
    await expect(bad).rejects.toMatchObject({ kind: "protocol" });
    socket.frame({ t: "part", of: 1, id: one.id, index: 1, count: 2, chunk: "[]}" });
    await expect(good).resolves.toEqual([]); expect(connector.status.kind).toBe("open"); connector.close();
  });
  it("passes through server limits and maps a newer error code to unknown", async () => {
    const { connector, open } = setup(); const socket = await open();
    const limited = connector.call("projects.list", {});
    let req = socket.frames().filter(frame => frame.t === "req").at(-1)!;
    const error = { code: "limit_exceeded", message: "max_project_files=20000, asked for 20001", retryable: false, uncertain: false, limit: { name: "max_project_files", max: 20000, actual: 20001 } };
    socket.frame({ t: "res", id: req.id, err: error }); await expect(limited).rejects.toMatchObject({ wire: error });
    const future = connector.call("projects.list", {}); req = socket.frames().filter(frame => frame.t === "req").at(-1)!;
    socket.frame({ t: "res", id: req.id, err: { code: "future_code", message: "new code", retryable: false, uncertain: false } });
    await expect(future).rejects.toMatchObject({ wire: { code: "unknown", message: "new code" } }); connector.close();
  });
  it("rejects reassembled replies above 80 MiB with the actual byte count", async () => {
    const { connector, open } = setup(); const socket = await open(); const result = connector.call("projects.list", {});
    const req = socket.frames().find(frame => frame.t === "req")!;
    const chunk = "x".repeat(4 * 1024 * 1024);
    for (let index = 0; index < 21; index++) socket.frame({ t: "part", of: 9, id: req.id, index, count: 22, chunk });
    await expect(result).rejects.toMatchObject({ wire: { code: "limit_exceeded", limit: { name: "max_reassembled_bytes", max: 83886080, actual: 88080384 } } }); connector.close();
  });
  it("does not send a read issued by an open-status listener twice", async () => {
    const { connector, open } = setup(); let result!: Promise<unknown>;
    connector.onStatus(status => { if (status.kind === "open") result = connector.call("projects.list", {}); });
    const socket = await open(); const frames = socket.frames().filter(frame => frame.t === "req");
    expect(frames).toHaveLength(1); socket.frame({ t: "res", id: frames[0].id, ok: [] }); await result; connector.close();
  });
  it("read offers have only to a daemon that reads it and answers unchanged or the value with its digest; call never sends have", async () => {
    const capable = { ...welcome, capabilities: [...welcome.capabilities, "value-unchanged-v1"] };
    const { connector, open } = setup(); const socket = await open(capable);
    const kept = connector.read("backend.describe", {}, { have: "d1" });
    const fresh = connector.read("backend.describe", {}, { have: "" });
    const plain = connector.call("backend.describe", {});
    const requests = socket.frames().filter(frame => frame.t === "req");
    expect(requests.map(frame => frame.have)).toEqual(["d1", "", undefined]);
    socket.frame({ t: "res", id: requests[0]!.id, ok: null, digest: "d1", unchanged: true });
    socket.frame({ t: "res", id: requests[1]!.id, ok: { name: "now" }, digest: "d2" });
    socket.frame({ t: "res", id: requests[2]!.id, ok: { name: "now" } });
    expect(await kept).toEqual({ unchanged: true, digest: "d1" });
    expect(await fresh).toEqual({ unchanged: false, value: { name: "now" }, digest: "d2" });
    expect(await plain).toEqual({ name: "now" });
    connector.close();
    const older = setup(); const socketOfOlder = await older.open();
    const answer = older.connector.read("backend.describe", {}, { have: "d1" });
    const request = socketOfOlder.frames().find(frame => frame.t === "req")!;
    expect(request).not.toHaveProperty("have");
    socketOfOlder.frame({ t: "res", id: request.id, ok: { name: "older" } });
    expect(await answer).toEqual({ unchanged: false, value: { name: "older" } });
    older.connector.close();
  });
});
