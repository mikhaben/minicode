import { afterAll, beforeAll, expect, it } from "vitest";
import { mkdir, readFile, rm, writeFile } from "node:fs/promises";
import { join } from "node:path";
import type { Block, DeviceView, DevicesListed, HostProject, HostSession, HostSessionSummary, MethodName, SessionSync } from "@minicode/protocol";
import { createTerminalInputs, type CallOptions, type MethodParams, type MethodResult, type TerminalInputLoss } from "@minicode/host";
import { createConnector } from "@minicode/host/connector";
import type { Connector, SocketLike } from "@minicode/host/connector";
import { pairWithHost, pairedConnectInfo, pairWebHost, webConnectInfo, type FetchLike } from "@minicode/host/pairing";
import { applySessionSync } from "../../core/src/sessionSync";
import { groupSessions, isListedProject } from "../../core/src/sessionList";
import { cachedSubscribe, createClient, withValueCache, type MachineAccess, type SavedLists, type SavedValue, type ValueCache } from "../../client/src/index";
import { BACKEND, command, DAEMON_WAIT, disposeTestDaemons, FRONTEND, startTestDaemon } from "./daemon";
import { probeOrigin } from "./probe";
import { Clock } from "../src/connector/socket.testHelpers";

let daemon: Awaited<ReturnType<typeof startTestDaemon>>;
let connector: Connector | undefined;
let pairedConnector: Connector | undefined;
const sockets: WebSocket[] = [];
const frames: { direction: "sent" | "received"; frame: Record<string, unknown> }[] = [];
let deflateFrames = 0;
const listeners = new Set<() => void>();
const wake = () => { for (const listener of listeners) listener(); };
let lost: { commandId: string; id?: number; socket?: WebSocket; response?: Record<string, unknown> } | undefined;

async function call<M extends MethodName>(method: M, params: MethodParams<M>, options: CallOptions = {}, source = connector!): Promise<MethodResult<M>> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), DAEMON_WAIT);
  try { return await source.call(method, params, { ...options, signal: controller.signal }); }
  catch (error) { if (controller.signal.aborted) throw new Error(`${method}: DAEMON_WAIT=${DAEMON_WAIT} ms elapsed`); throw error; }
  finally { clearTimeout(timer); }
}

function bounded<T>(label: string, work: Promise<T>): Promise<T> {
  let timer: ReturnType<typeof setTimeout>;
  const timeout = new Promise<never>((_, no) => { timer = setTimeout(() => no(new Error(`${label}: DAEMON_WAIT=${DAEMON_WAIT} ms elapsed`)), DAEMON_WAIT); });
  return Promise.race([work, timeout]).finally(() => clearTimeout(timer));
}

function until<T>(label: string, read: () => T | undefined): Promise<T> {
  return new Promise((yes, no) => {
    const timer = setTimeout(() => finish(new Error(`${label}: DAEMON_WAIT=${DAEMON_WAIT} ms elapsed`)), DAEMON_WAIT);
    function finish(error?: Error, value?: T) {
      clearTimeout(timer); listeners.delete(check);
      if (error) no(error); else yes(value!);
    }
    function check() { try { const value = read(); if (value !== undefined) finish(undefined, value); } catch (error) { finish(error as Error); } }
    listeners.add(check); check();
  });
}

function openSocket(url: string, protocols: string[], origin = true, accept = () => true): SocketLike {
  const NativeSocket = WebSocket as unknown as new (url: string, options: { protocols: string[]; headers: Record<string, string> }) => WebSocket;
  const native = origin ? new NativeSocket(url, { protocols, headers: { Origin: "http://localhost:1420" } }) : new WebSocket(url, protocols);
  sockets.push(native);
  const socket: SocketLike = {
    get binaryType() { return "arraybuffer"; }, set binaryType(value) { native.binaryType = value; },
    get readyState() { return native.readyState; },
    onopen: null, onmessage: null, onclose: null, onerror: null,
    send(data) {
      if (typeof data === "string") {
        const frame = JSON.parse(data); frames.push({ direction: "sent", frame });
        if (lost && frame.t === "req" && frame.commandId === lost.commandId) { lost.id = frame.id; lost.socket = native; }
      }
      native.send(data); wake();
    },
    close: (code, reason) => native.close(code, reason),
  };
  native.onopen = () => socket.onopen?.();
  native.onclose = event => { socket.onclose?.({ code: event.code, reason: event.reason }); wake(); };
  native.onerror = () => socket.onerror?.();
  native.onmessage = event => {
    if (typeof event.data === "string") {
      const frame = JSON.parse(event.data); frames.push({ direction: "received", frame });
      // Lose only the real response to one committed command; never fabricate a receipt.
      if (frame.t === "res" && frame.id === lost?.id) { lost.response = frame; wake(); return; }
    }
    if (event.data instanceof ArrayBuffer && event.data.byteLength && new DataView(event.data).getUint8(0) === 3) {
      deflateFrames++; frames.push({ direction: "received", frame: { binaryKind: 3, wireBytes: event.data.byteLength, declaredBytes: new DataView(event.data).getUint32(1) } });
    }
    if (accept()) socket.onmessage?.({ data: event.data as string | ArrayBuffer }); wake();
  };
  return socket;
}

function follow(sessionId: string) {
  let value: HostSession | undefined;
  let cursor: string | undefined;
  let failure: Error | undefined;
  let snapshots = 0;
  function apply(sync: SessionSync, nextCursor: string) {
    const next = applySessionSync(value, sync);
    if (next.kind !== "apply") failure = new Error(`Unusable session sync: ${JSON.stringify(sync)}`);
    else { value = next.next; cursor = nextCursor; }
    wake();
  }
  const subscription = connector!.subscribe("session", { sessionId }, {
    snapshot: (sync, cursor) => { snapshots++; apply(sync, cursor); }, event: apply,
    end: reason => { failure = new Error(`Session subscription ended ${reason}`); wake(); },
  });
  return {
    get value() { if (failure) throw failure; return value; }, get cursor() { return cursor; }, get snapshots() { return snapshots; }, subscription,
    wait(label: string, predicate: (session: HostSession) => boolean) { return until(label, () => { if (failure) throw failure; return value && predicate(value) ? value : undefined; }); },
  };
}
function assistantTexts(value: HostSession) { return (value.session.blocks ?? []).filter((block): block is Extract<Block, { role: "assistant" }> => block.role === "assistant").map(block => block.text); }
function uniqueBlocks(value: HostSession) {
  const ids = (value.session.blocks ?? []).map(block => block.id); expect(new Set(ids).size).toBe(ids.length); return ids;
}

beforeAll(async () => {
  daemon = await startTestDaemon();
  await probeOrigin(daemon);
  const scenarios = join(BACKEND, "server/tests/scenarios/flow");
  for (const [index, scenario] of ["turn", "approval"].entries()) {
    await writeFile(join(daemon.env.MINICODE_FAKE_SCENARIO_CLAUDE, `${index + 1}.jsonl`), await readFile(join(scenarios, `${scenario}.jsonl`), "utf8"));
  }
  const turn = await readFile(join(scenarios, "turn.jsonl"), "utf8");
  const appendSteps: object[] = [];
  let textDeltas = 0;
  for (const line of turn.trim().split("\n")) {
    const step = JSON.parse(line);
    if (step.emit?.event?.delta?.type === "text_delta") {
      step.emit.event.delta.text = textDeltas++ === 0 ? "é😀" : " encore 🐈";
      appendSteps.push(step, { pause: textDeltas === 1 ? "wire.append.first" : "wire.append.second" });
      continue;
    }
    if (step.emit?.type === "assistant") step.emit.message.content[0].text = "é😀 encore 🐈";
    if (step.emit?.type === "result") step.emit.result = "é😀 encore 🐈";
    appendSteps.push(step);
  }
  await writeFile(join(daemon.env.MINICODE_FAKE_SCENARIO_CLAUDE, "3.jsonl"), appendSteps.map(step => JSON.stringify(step)).join("\n") + "\n");
  connector = createConnector({
    openSocket, connectInfo: async () => ({ url: `ws://127.0.0.1:${daemon.port}/ws`, ticket: await daemon.mintTicket() }),
    client: { id: "wire-desktop", name: "Connector wire test", kind: "desktop", app: "minicode" }, features: ["binary", "terminal-v1", "gateway-stream-v1", "session-append-v1", "editor-preflight-v1"],
  });
  connector.onStatus(wake);
  await until("welcome", () => connector!.status.kind === "open" ? true : undefined);
});

afterAll(async () => {
  connector?.close();
  pairedConnector?.close();
  for (const socket of sockets) socket.close();
  listeners.clear();
  try { await writeFile(join(FRONTEND, "packages/host/wire/frames.log"), frames.map(value => JSON.stringify(value)).join("\n")); }
  finally { await disposeTestDaemons(); }
});

it("isolates replay scenarios and evidence per invocation and exposes idempotent disposal", async () => {
  const firstEvidence = join(daemon.env.MINICODE_TEST_ROOT, "first-replay-evidence");
  const secondEvidence = join(daemon.env.MINICODE_TEST_ROOT, "second-replay-evidence");
  const scenarioDirectory = join(BACKEND, "server/tests/scenarios/flow");
  const first = await startTestDaemon({ lifetimeMs: 180_000, evidenceDir: firstEvidence, scenarioDirectory });
  const second = await startTestDaemon({ lifetimeMs: 180_000, evidenceDir: secondEvidence, scenarioDirectory });
  try {
    expect(first.port).not.toBe(second.port);
    expect(await readFile(join(first.env.MINICODE_FAKE_SCENARIO_CLAUDE, "turn.jsonl"), "utf8"))
      .toBe(await readFile(join(scenarioDirectory, "turn.jsonl"), "utf8"));
    await first.api("projects.list", {});
    await second.api("projects.list", {});
  } finally {
    await first.dispose();
    await second.dispose();
  }
  expect(await readFile(join(firstEvidence, "daemon.log"), "utf8")).toContain("--- daemon ---");
  expect(await readFile(join(secondEvidence, "daemon.log"), "utf8")).toContain("--- daemon ---");
  await first.dispose();
});

it("runs the eight connector acceptance steps against the isolated daemon", async () => {
  const host = connector!;
  const root = daemon.env.MINICODE_TEST_ROOT;
  const repo = join(root, "repo"); await mkdir(repo);
  await command("/usr/bin/git", ["init", repo], root, daemon.env);
  await writeFile(join(repo, "README.md"), "wire fixture\n");
  await command("/usr/bin/git", ["-C", repo, "add", "README.md"], root, daemon.env);
  await command("/usr/bin/git", ["-C", repo, "commit", "-m", "fixture"], root, daemon.env);
  const project = await call("projects.open", { cwd: repo });
  const session = await call("sessions.create", { projectId: project.id, harness: "claude", model: "claude:sonnet-5", runtimeMode: "supervised" });
  const live = follow(session.sessionId);
  await live.wait("initial session snapshot", () => true);
  console.log("1. temp Git project and fake-harness session created");

  await call("sessions.send", { sessionId: session.sessionId, text: "Say hello" }, { commandId: "wire-send" });
  const settled = await live.wait("settled streamed turn", value => value.status === "idle" && assistantTexts(value).includes("Hello, world."));
  expect((settled.session.blocks ?? []).find(block => block.role === "user" && block.id === "wire-send")).toMatchObject({ turn: { state: "settled" } });
  const before = uniqueBlocks(settled);
  console.log("2. session subscription reached a settled turn");

  const approvalSession = await call("sessions.create", { projectId: project.id, harness: "claude", model: "claude:sonnet-5", runtimeMode: "supervised" });
  const approvalLive = follow(approvalSession.sessionId);
  await approvalLive.wait("approval session snapshot", () => true);
  await call("sessions.send", { sessionId: approvalSession.sessionId, text: "List the files" });
  const waiting = await approvalLive.wait("fake approval", value => (value.session.blocks ?? []).some(block => (block.role === "tool" && block.approval?.requestId === "perm_1") || (block.role === "approval" && block.requestId === "perm_1")));
  await call("sessions.approve", { sessionId: approvalSession.sessionId, runId: waiting.runId!, requestId: "perm_1", decision: "allow" });
  await approvalLive.wait("turn settled after approval", value => value.status === "idle" && assistantTexts(value).includes("Two entries."));
  const fakeLog = (await readFile(daemon.env.MINICODE_FAKE_LOG_CLAUDE, "utf8")).split("\n").filter(Boolean).map(line => JSON.parse(line));
  expect(fakeLog.some(record => typeof record.stdin === "string" && record.stdin.includes('"behavior":"allow"'))).toBe(true);
  console.log("3. real approval answered and continued the fake turn");

  const terminal = await call("terminals.create", { cwd: repo, cols: 80, rows: 24, shell: join(root, "harness-bin/fake-shell") });
  let terminalReady = false; let output = ""; let expectedOffset: number | undefined; let terminalFailure: Error | undefined;
  const terminalSub = createTerminalInputs().subscribe(undefined, { terminalId: terminal.terminalId }, (params, handlers) => host.subscribe("terminal", params, handlers), {
    snapshot: data => { terminalReady = true; expectedOffset = data.end; wake(); },
    event: () => wake(),
    output: (offset, bytes) => { if (offset !== expectedOffset) terminalFailure = new Error(`Binary offset ${offset}, expected ${expectedOffset}`); expectedOffset = offset + bytes.length; output += new TextDecoder().decode(bytes); wake(); },
    replay: bytes => { output += new TextDecoder().decode(bytes); wake(); },
    lost: loss => { terminalFailure = new Error(`Input lost: ${JSON.stringify(loss)}`); wake(); },
  });
  await until("terminal snapshot", () => terminalReady ? true : undefined);
  terminalSub.write(new TextEncoder().encode("echo hi\n"));
  await until("binary echo", () => { if (terminalFailure) throw terminalFailure; return output.includes("hi\n") ? true : undefined; });
  terminalSub.close(); await call("terminals.kill", { terminalId: terminal.terminalId });
  console.log("4. terminal echoed hi through real binary frames");

  const lastCursor = live.cursor;
  const snapshots = live.snapshots;
  const reconnected = until("socket drop status", () => host.status.kind === "reconnecting" ? true : undefined);
  sockets.at(-1)!.close(); await reconnected;
  await until("replacement welcome and resumed snapshot", () => host.status.kind === "open" && live.snapshots > snapshots ? true : undefined);
  const resumed = frames.filter(item => item.direction === "sent" && item.frame.t === "sub" && item.frame.topic === "session" && (item.frame.params as { sessionId: string }).sessionId === session.sessionId).at(-1)!;
  expect(resumed.frame.cursor).toBe(lastCursor);
  expect(uniqueBlocks(live.value!)).toEqual(before);
  console.log("5. socket reconnect resumed the cursor without duplicate blocks");

  const priorBoot = host.status.kind === "open" ? host.status.welcome.bootId : "";
  const restartSnapshots = live.snapshots;
  await daemon.stop(); await daemon.start();
  await until("daemon restart and subscription resume", () => host.status.kind === "open" && host.status.welcome.bootId !== priorBoot && live.snapshots > restartSnapshots ? true : undefined);
  expect(uniqueBlocks(live.value!)).toEqual(before);
  console.log("6. daemon stop/start resumed live subscriptions");

  lost = { commandId: "wire-lost-response" };
  const lostPromise = call("sessions.update", { projectId: project.id, sessionId: session.sessionId, title: "Recovered receipt" }, { commandId: lost.commandId });
  // Attach rejection handling before deliberately stopping the connection.
  const loss = lostPromise.then(() => { throw new Error("Lost response unexpectedly delivered"); }, error => error);
  const original = await until("committed response held at transport boundary", () => lost?.response);
  expect(original).toHaveProperty("ok");
  await daemon.stop(); expect(await loss).toMatchObject({ kind: "disconnected", uncertain: true });
  expect(host.outbox).toMatchObject([{ commandId: "wire-lost-response", state: "uncertain" }]);
  lost = undefined;
  await daemon.start(); await until("welcome for explicit retry", () => host.status.kind === "open" ? true : undefined);
  await bounded("explicit receipt retry", host.retry("wire-lost-response")); expect(host.outbox).toEqual([]);
  const retried = frames.filter(item => item.direction === "sent" && item.frame.t === "req" && item.frame.commandId === "wire-lost-response").at(-1)!;
  const reply = frames.findLast(item => item.direction === "received" && item.frame.t === "res" && item.frame.id === retried.frame.id)!;
  expect(reply.frame.ok).toEqual(original.ok);
  console.log("7. uncertain command retried its identical persisted receipt");

  let paths: string[] | undefined;
  host.onClientRequest("editorPreflight", async params => { paths = params.paths; wake(); return { blockers: [] }; });
  const worktree = await call("worktrees.create", { projectId: project.id, branch: "wire-preflight" });
  const removal = await call("worktrees.remove", { projectId: project.id, path: worktree.path });
  expect(paths).toContain(worktree.path); expect(removal).toMatchObject({ removed: true });
  console.log("8. editorPreflight answered a real worktree removal");
  live.subscription.close(); approvalLive.subscription.close();
});

it("terminal input: every byte reaches the shell once when the socket drops between two inputs", async () => {
  // Catches input typed during the outage being dropped (the reported bug) and a resend after a lost answer applied twice.
  const host = connector!;
  const root = daemon.env.MINICODE_TEST_ROOT;
  await until("open connector", () => host.status.kind === "open" ? true : undefined);
  const terminal = await call("terminals.create", { cwd: root, cols: 80, rows: 24, shell: join(root, "harness-bin/fake-shell") });
  let snapshots = 0; let output = ""; const losses: TerminalInputLoss[] = [];
  const terminalSub = createTerminalInputs().subscribe(undefined, { terminalId: terminal.terminalId }, (params, handlers) => host.subscribe("terminal", params, handlers), {
    snapshot: () => { snapshots++; wake(); }, event: () => wake(),
    output: (_offset, bytes) => { output += new TextDecoder().decode(bytes); wake(); },
    lost: loss => { losses.push(loss); wake(); },
  });
  const encode = (text: string) => new TextEncoder().encode(text);
  await until("terminal snapshot", () => snapshots === 1 ? true : undefined);
  terminalSub.write(encode("echo a\n"));
  await until("first unit echoed", () => output.includes("a\n") ? true : undefined);
  const reconnecting = until("socket drop status", () => host.status.kind === "reconnecting" ? true : undefined);
  terminalSub.write(encode("echo b\n"));
  sockets.at(-1)!.close(); await reconnecting;
  terminalSub.write(encode("echo c\n"));
  await until("resubscribed terminal snapshot", () => snapshots >= 2 ? true : undefined);
  terminalSub.write(encode("count\n"));
  await until("shell byte count", () => /count \d+\n/.test(output) ? true : undefined);
  // `echo a\n`, `echo b\n` and `echo c\n` once each: 7 + 7 + 7 bytes before `count`.
  expect(output.match(/count \d+\n/)![0]).toBe("count 21\n");
  expect(losses).toEqual([]);
  terminalSub.close(); await call("terminals.kill", { terminalId: terminal.terminalId });
});

it("pairs a no-Origin mobile connector and revokes its own device against the isolated daemon", async () => {
  const base = `http://127.0.0.1:${daemon.port}`;
  const pairing = await daemon.api("auth.pairing.create", { base });
  expect(pairing.link).toBe(`${base}/pair#code=${pairing.code}`);
  console.log("pairing 1. CLI created a dev-loopback pairing link");

  const request: FetchLike = (url, init) => fetch(url, { ...init, signal: AbortSignal.timeout(DAEMON_WAIT) });
  const record = await bounded("HTTP device pairing", pairWithHost(request, pairing.link, { name: "Wire iPhone", kind: "mobile", app: "minicode" }));
  const described = await call("backend.describe", {});
  expect(record).toMatchObject({ baseUrl: base, name: described.name ?? described.hostName, environmentId: connector!.status.kind === "open" ? connector!.status.welcome.environmentId : undefined });
  expect(record.deviceId).not.toBe(""); expect(record.deviceToken).not.toBe("");
  console.log("pairing 2. HTTP pairing returned a device record");

  const connectInfo = pairedConnectInfo(request, record);
  pairedConnector = createConnector({ connectInfo, openSocket: (url, protocols) => openSocket(url, protocols, false),
    client: { id: "wire-mobile", name: "Wire iPhone", kind: "mobile", app: "minicode" }, features: ["binary", "terminal-v1", "gateway-stream-v1"] });
  pairedConnector.onStatus(wake);
  await until("mobile welcome", () => pairedConnector!.status.kind === "open" ? true : undefined);
  expect(await call("projects.list", {}, {}, pairedConnector)).toEqual(await call("projects.list", {}));
  let devices: DeviceView[] | undefined;
  const receive = (listed: DevicesListed) => { devices = listed.devices; wake(); };
  const devicesSub = connector!.subscribe("auth.devices", {}, { snapshot: receive, event: receive });
  expect(await until("paired device in auth.devices", () => devices?.find(device => device.deviceId === record.deviceId))).toMatchObject({ kind: "mobile", name: "Wire iPhone" });
  console.log("pairing 3. no-Origin mobile connection opened and read projects");

  await expect(bounded("used-code rejection", pairWithHost(request, pairing.link, { name: "Second device", kind: "mobile", app: "minicode" }))).rejects.toMatchObject({ reason: "code_rejected" });
  console.log("pairing 4. the used code was rejected");

  expect(await call("auth.devices.revoke", { deviceId: record.deviceId }, {}, pairedConnector)).toEqual({});
  await until("revoked mobile connection", () => pairedConnector!.status.kind === "failed" ? true : undefined);
  expect(pairedConnector.status).toMatchObject({ kind: "failed", reason: "unpaired" });
  expect(await bounded("revoked-token refusal", connectInfo())).toMatchObject({ reason: "unpaired" });
  await until("revoked device leaves auth.devices", () => devices && !devices.some(device => device.deviceId === record.deviceId) ? true : undefined);
  devicesSub.close();
  console.log("pairing 5. self-revoke answered before failing unpaired, and the next ticket was refused");
});

it("probe: real backend ping keeps a quiet connector alive; a blackholed socket drops", async () => {
  const clock = new Clock(); let blackhole = false;
  const source = createConnector({
    scheduler: clock.scheduler,
    connectInfo: async () => ({ url: `ws://127.0.0.1:${daemon.port}/ws`, ticket: await daemon.mintTicket() }),
    openSocket: (url, protocols) => openSocket(url, protocols, true, () => !blackhole),
    client: { id: "wire-probe", name: "Wire probe", kind: "desktop", app: "minicode" }, features: ["gateway-stream-v1"],
  });
  const stop = source.onStatus(wake);
  try {
    await until("probe welcome", () => source.status.kind === "open" ? true : undefined);
    const start = frames.length;
    clock.advance(15_000);
    const request = frames.slice(start).find(item => item.direction === "sent" && item.frame.method === "backend.ping")!;
    expect(request).toBeDefined();
    await until("probe response", () => frames.slice(start).some(item => item.direction === "received" && item.frame.t === "res" && item.frame.id === request.frame.id) ? true : undefined);
    clock.advance(10_000); expect(source.status.kind).toBe("open");
    blackhole = true; clock.advance(5_000); clock.advance(10_000);
    expect(source.status.kind).toBe("reconnecting");
  } finally { stop(); source.close(); }
});

it("takeover: same-principal hello replaces the older connection without automatic redial", async () => {
  const make = () => createConnector({
    openSocket, connectInfo: async () => ({ url: `ws://127.0.0.1:${daemon.port}/ws`, ticket: await daemon.mintTicket() }),
    client: { id: "wire-takeover", name: "Wire takeover", kind: "desktop", app: "minicode" }, features: [],
  });
  const older = make(); let newer: Connector | undefined;
  const stopOlder = older.onStatus(wake); let stopNewer: (() => void) | undefined;
  try {
    await until("older welcome", () => older.status.kind === "open" ? true : undefined);
    newer = make(); stopNewer = newer.onStatus(wake);
    await until("newer welcome and older replacement", () => newer!.status.kind === "open" && older.status.kind === "failed" ? true : undefined);
    expect(older.status).toMatchObject({ kind: "failed", reason: "replaced" });
    const count = sockets.length; older.wake();
    expect(await call("backend.ping", {}, {}, newer)).toEqual({}); expect(sockets).toHaveLength(count);
    older.reconnect();
    await until("explicit retry takes over again", () => older.status.kind === "open" && newer!.status.kind === "failed" ? true : undefined);
    expect(newer.status).toMatchObject({ kind: "failed", reason: "replaced" });
  } finally { stopOlder(); stopNewer?.(); older.close(); newer?.close(); }
});

it("deflate: an opted-in remote connector reads actual compressed daemon frames", async () => {
  const source = createConnector({
    // The injected factory maps this logical remote endpoint to the isolated loopback daemon.
    connectInfo: async () => ({ url: "wss://wire.remote.test/ws", ticket: await daemon.mintTicket() }),
    openSocket: (_url, protocols) => openSocket(`ws://127.0.0.1:${daemon.port}/ws`, protocols),
    client: { id: "wire-deflate", name: "Wire deflate", kind: "desktop", app: "minicode" }, features: ["gateway-stream-v1"], compress: true,
  });
  const stop = source.onStatus(wake);
  try {
    await until("deflate welcome", () => source.status.kind === "open" ? true : undefined);
    expect(source.status.kind === "open" && source.status.welcome.capabilities).toContain("deflate-v1");
    const path = join(daemon.env.MINICODE_TEST_ROOT, "deflate.txt"), text = "é😀 compress me\n".repeat(8192);
    await writeFile(path, text); const before = deflateFrames;
    expect(await call("files.readText", { path }, {}, source)).toMatchObject({ content: text });
    expect(deflateFrames).toBeGreaterThan(before);
  } finally { stop(); source.close(); }
});

it("append: real streamed Unicode appends equal a fresh daemon snapshot", async () => {
  const project = (await call("projects.list", {}))[0];
  const session = await call("sessions.create", { projectId: project.id, harness: "claude", model: "claude:sonnet-5", runtimeMode: "supervised" });
  const live = follow(session.sessionId);
  const pause = join(daemon.env.MINICODE_TEST_ROOT, "pause");
  await mkdir(pause, { recursive: true });
  try {
    await live.wait("append initial snapshot", () => true);
    await call("sessions.send", { sessionId: session.sessionId, text: "Say hello" });
    await live.wait("append baseline flushed", value => assistantTexts(value).includes("é😀"));
    const before = frames.length;
    await writeFile(join(pause, "wire.append.first.release"), "");
    await live.wait("append suffix flushed", value => assistantTexts(value).includes("é😀 encore 🐈"));
    const append = frames.slice(before).flatMap(item => {
      const sync = item.frame.data as SessionSync | undefined;
      return sync?.kind === "delta" ? sync.appends ?? [] : [];
    });
    expect(append).toContainEqual(expect.objectContaining({ from: 3, append: " encore 🐈" }));
    await writeFile(join(pause, "wire.append.second.release"), "");
    await live.wait("append turn settled", value => value.status === "idle");
    let fresh: HostSession | undefined;
    const subscription = connector!.subscribe("session", { sessionId: session.sessionId }, {
      snapshot(sync) { if (sync.kind === "snapshot") fresh = sync.value; wake(); },
    });
    try {
      await until("append comparison snapshot", () => fresh);
      expect(assistantTexts(live.value!)).toEqual(assistantTexts(fresh!));
      expect(assistantTexts(fresh!)).toContain("é😀 encore 🐈");
    } finally { subscription.close(); }
  } finally {
    await writeFile(join(pause, "wire.append.first.release"), "");
    await writeFile(join(pause, "wire.append.second.release"), "");
    live.subscription.close();
  }
});

it("web cookie: browser helpers pair without a token and each dial uses the cookie", async () => {
  const base = `http://127.0.0.1:${daemon.port}`;
  const pairing = await daemon.api("auth.pairing.create", { base });
  let cookie = "";
  const request: FetchLike = async (url, init) => {
    expect(init.headers.Authorization).toBeUndefined();
    const response = await fetch(url, { ...init, headers: { ...init.headers, Origin: base, "Sec-Fetch-Site": "same-origin", ...(cookie ? { Cookie: cookie } : {}) }, signal: AbortSignal.timeout(DAEMON_WAIT) });
    const setCookie = response.headers.get("set-cookie");
    if (setCookie) cookie = setCookie.split(";")[0];
    if (url.endsWith("/auth/pair") && response.status === 200) expect(await response.clone().json()).not.toHaveProperty("deviceToken");
    return response;
  };
  const keys = new Map<string, string>();
  const record = await bounded("web HTTP pairing", pairWebHost(request, pairing.link, { getItem: key => keys.get(key) ?? null, setItem: (key, value) => { keys.set(key, value); }, removeItem: key => { keys.delete(key); } }));
  expect(record).not.toHaveProperty("deviceToken"); expect(cookie).not.toBe("");
  const connectInfo = webConnectInfo(request, base);
  const source = createConnector({ connectInfo, openSocket,
    client: { id: "wire-web", name: "Wire browser", kind: "web", app: "minicode" }, features: ["session-append-v1"] });
  const stop = source.onStatus(wake);
  try {
    await until("web cookie welcome", () => source.status.kind === "open" ? true : undefined);
    expect(await call("projects.list", {}, {}, source)).toEqual(await call("projects.list", {}));
    await call("auth.devices.revoke", { deviceId: record.deviceId });
    await until("web cookie revoked", () => source.status.kind === "failed" ? true : undefined);
    expect(source.status).toMatchObject({ kind: "failed", reason: "unpaired" });
    expect(await bounded("revoked cookie ticket", connectInfo())).toMatchObject({ reason: "unpaired" });
  } finally { stop(); source.close(); }
});

it("membership: a folder registered for work stays out of project choices, keeps its sessions by id, and projects.add lists it", async () => {
  const root = daemon.env.MINICODE_TEST_ROOT;
  const added = join(root, "membership-added"), work = join(root, "membership-work");
  await mkdir(added); await mkdir(work);
  let projects: HostProject[] | undefined;
  const receive = (list: HostProject[]) => { projects = list; wake(); };
  const topic = connector!.subscribe("projects", {}, { snapshot: receive, event: receive });
  const sessionRows = new Map<string, HostSessionSummary[]>();
  const lists: { close(): void }[] = [];
  function listSessions(projectId: string) {
    let rows: HostSessionSummary[] = [];
    const subscription = connector!.subscribe("sessions.list", { projectId }, {
      snapshot: value => { if (Array.isArray(value)) rows = value; sessionRows.set(projectId, rows); wake(); },
      event: value => {
        if (value.kind === "upsert") rows = [...rows.filter(row => row.id !== value.session.id), value.session];
        else if (value.kind === "remove") rows = rows.filter(row => row.id !== value.sessionId);
        sessionRows.set(projectId, rows); wake();
      },
    });
    lists.push(subscription);
    return subscription;
  }
  const choices = () => (projects ?? []).filter(isListedProject).map(project => project.id);
  try {
    const user = await call("projects.add", { cwd: added });
    expect(user.unlisted).toBeUndefined();
    const lookedUp = await call("projects.open", { cwd: work });
    expect(lookedUp.unlisted).toBe(true);
    const shown = await until("execution folder in the projects topic", () => projects?.some(project => project.id === lookedUp.id) ? projects : undefined);
    expect(shown.find(project => project.id === lookedUp.id)).toMatchObject({ id: lookedUp.id, cwd: lookedUp.cwd, unlisted: true });
    expect(choices()).toContain(user.id);
    expect(choices()).not.toContain(lookedUp.id);
    expect(await call("projects.open", { cwd: added })).toEqual(user);
    console.log("membership 1. projects.open registered an unlisted folder; the user's Add stayed listed");

    const root1 = await call("sessions.create", { projectId: lookedUp.id, harness: "claude", model: "claude:sonnet-5", runtimeMode: "supervised" });
    listSessions(lookedUp.id);
    await until("hidden project's session by id", () => sessionRows.get(lookedUp.id)?.some(row => row.id === root1.sessionId) ? true : undefined);
    const machine = (rows: HostSessionSummary[]) => rows.map(session => ({ machine: "wire", session }));
    const known = () => (projects ?? []).map(project => ({ machine: "wire", project }));
    const hidden = groupSessions(machine(sessionRows.get(lookedUp.id)!), "projects", known());
    expect(hidden.map(group => [group.key, group.headerless, group.rows.map(row => row.session.id)])).toEqual([["unlisted", true, [root1.sessionId]]]);
    console.log("membership 2. the hidden folder's session listed by its known id in a headerless group");

    const promoted = await call("projects.add", { cwd: work });
    expect(promoted).toEqual({ id: lookedUp.id, cwd: lookedUp.cwd, name: lookedUp.name });
    await until("added folder listed in the projects topic", () => choices().includes(lookedUp.id) ? true : undefined);
    expect((projects ?? []).filter(project => project.cwd === lookedUp.cwd)).toHaveLength(1);
    expect(await call("projects.open", { cwd: work })).toEqual(promoted);
    expect(choices()).toContain(lookedUp.id);
    const listed = groupSessions(machine(sessionRows.get(lookedUp.id)!), "projects", known());
    expect(listed.map(group => [group.key, group.title, group.rows.map(row => row.session.id)])).toEqual([[`wire\n${lookedUp.id}`, lookedUp.name, [root1.sessionId]]]);
    console.log("membership 3. projects.add listed the folder under its id with its session");

    const later = join(root, "membership-gone");
    await mkdir(later);
    const gone = await call("projects.open", { cwd: later });
    const root2 = await call("sessions.create", { projectId: gone.id, harness: "claude", model: "claude:sonnet-5", runtimeMode: "supervised" });
    await rm(later, { recursive: true });
    await expect(call("projects.open", { cwd: later })).rejects.toMatchObject({ wire: { code: "not_found", reason: "path_not_found" } });
    listSessions(gone.id);
    await until("removed folder's session by its known id", () => sessionRows.get(gone.id)?.some(row => row.id === root2.sessionId) ? true : undefined);
    expect((projects ?? []).filter(project => project.cwd === gone.cwd)).toHaveLength(1);
    console.log("membership 4. a removed folder's session still lists by its known project id");
  } finally {
    for (const list of lists) list.close();
    topic.close();
  }
});

it("queued send: a send whose answer was lost is sent again under its command id and the session holds one user block", async () => {
  const host = connector!;
  const root = daemon.env.MINICODE_TEST_ROOT;
  await until("open connector", () => host.status.kind === "open" ? true : undefined);
  await writeFile(join(daemon.env.MINICODE_FAKE_SCENARIO_CLAUDE, "default.jsonl"), await readFile(join(BACKEND, "server/tests/scenarios/flow/turn.jsonl"), "utf8"));
  const repo = join(root, "queued-send"); await mkdir(repo);
  const project = await call("projects.open", { cwd: repo });
  const session = await call("sessions.create", { projectId: project.id, harness: "claude", model: "claude:sonnet-5", runtimeMode: "supervised" });
  const live = follow(session.sessionId);
  await live.wait("queued send session snapshot", () => true);
  const params = { sessionId: session.sessionId, text: "Say hello" };
  lost = { commandId: "wire-queued-send" };
  const loss = call("sessions.send", params, { commandId: lost.commandId }).then(() => { throw new Error("Lost send answer unexpectedly delivered"); }, error => error);
  const original = await until("send answer held at transport boundary", () => lost?.response);
  const reconnecting = until("socket drop status", () => host.status.kind === "reconnecting" ? true : undefined);
  lost.socket!.close(); await reconnecting;
  expect(await loss).toMatchObject({ kind: "disconnected", uncertain: true });
  lost = undefined;
  host.discard("wire-queued-send");
  await until("welcome after the drop", () => host.status.kind === "open" ? true : undefined);
  const again = await call("sessions.send", params, { commandId: "wire-queued-send" });
  expect(again).toEqual(original.ok);
  const settled = await live.wait("queued send settled", value => value.status === "idle" && assistantTexts(value).includes("Hello, world."));
  const users = (settled.session.blocks ?? []).filter(block => block.role === "user");
  expect(users.map(block => block.id)).toEqual(["wire-queued-send"]);
  expect(assistantTexts(settled).filter(text => text === "Hello, world.")).toHaveLength(1);
  uniqueBlocks(settled);
  live.subscription.close();
});

it("resume: a second connection that holds lists and values downloads no row and no value it holds, and a row deleted while it was away is gone", async () => {
  const root = daemon.env.MINICODE_TEST_ROOT;
  const repo = join(root, "resume"); await mkdir(repo);
  const project = await call("projects.open", { cwd: repo });
  const kept = await call("sessions.create", { projectId: project.id, harness: "claude", model: "claude:sonnet-5", runtimeMode: "supervised" });
  let gate: Promise<void> | undefined;
  const phoneSockets: SocketLike[] = [];
  const phone = createConnector({
    openSocket: (url, protocols) => { const socket = openSocket(url, protocols); phoneSockets.push(socket); return socket; },
    connectInfo: async () => { await gate; return { url: `ws://127.0.0.1:${daemon.port}/ws`, ticket: await daemon.mintTicket() }; },
    client: { id: "wire-phone-resume", name: "Resume phone", kind: "desktop", app: "minicode" }, features: ["binary", "gateway-stream-v1"],
  });
  phone.onStatus(wake);
  const values = new Map<string, SavedValue<unknown>>();
  const valueCache: ValueCache = { read: <T>(_env: string, key: string) => values.get(key) as SavedValue<T> | undefined, write(_env, key, value) { values.set(key, value); }, forget() {}, retainProjects() {} };
  const lists: { held?: SavedLists } = {};
  const access: MachineAccess = {
    status: () => phone.status, subscribeStatus: (_env, listener) => phone.onStatus(listener),
    subscribe: (topic, params, handlers, _env, options = {}) => { const { resumeCursor, ...rest } = options; return phone.subscribe(topic, params, handlers, { ...rest, cursor: resumeCursor?.() ?? rest.cursor }); },
  };
  const machines = withValueCache(access, (method, params, options) => phone.read(method, params, { ...options, env: undefined }), valueCache);
  const client = createClient({ host: phone, machines, cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} }, valueCache,
    listCache: { read: () => lists.held, write(_env, saved) { lists.held = saved; }, forget() {} }, notify: run => { run(); return () => {}; } });
  let settings = 0;
  try {
    const env = await until("phone welcome", () => phone.status.kind === "open" ? phone.status.welcome.environmentId : undefined);
    expect(phone.status.kind === "open" && phone.status.welcome.capabilities).toContain("value-unchanged-v1");
    const index = client.indexes.acquire(env);
    const settled = () => { const state = index.getSnapshot(); return state.loaded && !state.error && state.projects.every(item => state.freshProjects.has(item.id)) ? state : undefined; };
    cachedSubscribe(machines)("settings", {}, { saved() {}, snapshot: () => { settings++; wake(); }, event() {} }, env);
    index.subscribe(wake);
    await until("first lists and settings", () => settled()?.rows.some(row => row.id === kept.sessionId) && settings === 1 ? true : undefined);
    const live = await call("sessions.create", { projectId: project.id, harness: "claude", model: "claude:sonnet-5", runtimeMode: "supervised" });
    await until("live row by event", () => index.getSnapshot().rows.some(row => row.id === live.sessionId) ? true : undefined);
    expect(await machines.callCached("backend.describe", {}, env, () => {})).toHaveProperty("bootId");
    let release!: () => void;
    gate = new Promise(resolve => { release = resolve; });
    const away = until("phone link down", () => phone.status.kind === "reconnecting" ? true : undefined);
    phoneSockets.at(-1)!.close(); await away;
    await call("sessions.delete", { projectId: project.id, sessionId: live.sessionId });
    const mark = frames.length;
    gate = undefined; release();
    await until("phone back", () => phone.status.kind === "open" ? true : undefined);
    await until("lists and settings fresh again", () => settled() && settings === 2 ? true : undefined);
    expect(await machines.callCached("backend.describe", {}, env, () => {})).toHaveProperty("bootId");
    const later = frames.slice(mark);
    const subs = new Map(later.filter(item => item.direction === "sent" && item.frame.t === "sub").map(item => [item.frame.id as number, item.frame]));
    const answers = later.filter(item => item.direction === "received" && (item.frame.t === "snap" || item.frame.t === "evt") && subs.has(item.frame.id as number)).map(item => ({ topic: subs.get(item.frame.id as number)!.topic as string, frame: item.frame }));
    const listAnswers = answers.filter(item => item.topic === "sessions.list").map(item => item.frame.data as { kind?: string; sessions?: unknown[]; removed?: string[] });
    expect(listAnswers.length).toBeGreaterThan(0);
    expect(listAnswers.every(data => !Array.isArray(data) && (data.kind === "unchanged" || (data.kind === "changed" && data.sessions!.length === 0)))).toBe(true);
    expect(listAnswers.flatMap(data => data.removed ?? [])).toEqual([live.sessionId]);
    for (const topic of ["settings", "projects", "pins"]) expect(answers.filter(item => item.topic === topic).map(item => [item.frame.unchanged, item.frame.data])).toEqual(answers.filter(item => item.topic === topic).map(() => [true, null]));
    const reads = later.filter(item => item.direction === "sent" && item.frame.t === "req" && item.frame.method === "backend.describe").map(item => item.frame.id);
    expect(later.filter(item => item.direction === "received" && item.frame.t === "res" && reads.includes(item.frame.id)).map(item => [item.frame.unchanged, item.frame.ok])).toEqual([[true, null]]);
    const rows = index.getSnapshot().rows.map(row => row.id);
    expect(rows).toContain(kept.sessionId); expect(rows).not.toContain(live.sessionId);
    index.release();
  } finally { client.dispose(); phone.close(); }
  const ended = await (async () => {
    const deadline = Date.now() + DAEMON_WAIT;
    while (Date.now() < deadline) {
      const lines = (await readFile(join(root, "data/logs/host.log"), "utf8")).split("\n").filter(line => line.includes("\"connection.ended\"") && line.includes("\"wire-phone-resume\""));
      if (lines.length >= 2) return lines.map(line => JSON.parse(line) as Record<string, unknown>);
      await new Promise(resolve => setTimeout(resolve, 50));
    }
    throw new Error(`connection.ended for both resume connections: DAEMON_WAIT=${DAEMON_WAIT} ms elapsed`);
  })();
  for (const [index, record] of ended.entries()) console.log(`resume connection ${index + 1}: frames_in=${record.frames_in} bytes_in=${record.bytes_in} frames_out=${record.frames_out} bytes_out=${record.bytes_out}`);
  expect(Number(ended[1]!.bytes_out)).toBeLessThan(Number(ended[0]!.bytes_out));
});
