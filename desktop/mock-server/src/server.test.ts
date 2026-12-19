import { spawn } from "node:child_process";
import { once } from "node:events";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { inflateRawSync } from "node:zlib";
import { afterEach, describe, expect, it } from "vitest";
import { WebSocket as NodeSocket } from "ws";
import { createConnector, type Connector, type SocketLike } from "@minicode/host/connector";
import { createMockHost, createRealScheduler } from "@minicode/host/mock";
import type { HostDataSource, SubscriptionHandlers, TopicParams } from "@minicode/host";
import { mockWorld, type MockWorld } from "@minicode/minibot/mockWorld";
import { PROTOCOL_GENERATION } from "@minicode/protocol";
import type { HostSession, MinibotProfile, SessionSync, TopicName, Welcome } from "@minicode/protocol";
import { minibotOverlay } from "./minibot-overlays/index";
import { parseArguments, startMockServer, type MockServer, type MockServerOptions } from "./server";

const PACKAGE = join(dirname(fileURLToPath(import.meta.url)), "..");
const WAIT_MS = 10_000;
const cleanups: (() => void | Promise<void>)[] = [];
afterEach(async () => { for (const cleanup of cleanups.splice(0).reverse()) await cleanup(); });

it("accepts an explicit onboarded MiniBot capture fixture only for MiniBot", () => {
  expect(parseArguments(["--minibot", "forbidden", "--fixture", "onboarded"])).toEqual({ minibot: "forbidden", fixture: "onboarded" });
  expect(() => parseArguments(["--scenario", "demo", "--fixture", "onboarded"])).toThrow("due-reminder");
  expect(() => parseArguments(["--minibot", "home", "--fixture", "due-reminder"])).toThrow("onboarded");
});

it("accepts a manual scenario clock without changing real-time defaults", () => {
  expect(parseArguments(["--scenario", "demo", "--clock", "manual"])).toEqual({ scenario: "demo", clock: "manual" });
  expect(parseArguments(["--scenario", "demo"])).toEqual({ scenario: "demo" });
  expect(() => parseArguments(["--scenario", "demo", "--clock", "fast"])).toThrow("--clock supports manual, not fast");
  expect(() => parseArguments(["--minibot", "home", "--clock", "manual"])).toThrow("--clock manual applies only to --scenario");
  expect(() => parseArguments(["--scenario", "demo", "--fixture", "due-reminder", "--clock", "manual"])).toThrow("due-reminder owns its clock");
});

it("seeds the recording showcase only where it applies", async () => {
  expect(parseArguments(["--scenario", "demo", "--fixture", "showcase", "--seed", "42"])).toEqual({ scenario: "demo", fixture: "showcase", seed: 42 });
  expect(() => parseArguments(["--scenario", "demo", "--seed", "42"])).toThrow("--seed applies only to --fixture showcase");
  expect(() => parseArguments(["--minibot", "home", "--seed", "42"])).toThrow("--seed applies only to --fixture showcase");
  expect(() => parseArguments(["--scenario", "demo", "--fixture", "showcase", "--seed", "1234567890"])).toThrow("at most 9 digits; got 1234567890");
  expect(() => parseArguments(["--scenario", "demo", "--fixture", "showcase", "--workspace", "sidebar"])).toThrow("drop --workspace");
  const [named, again, drawn] = [await serve({ scenario: "demo", fixture: "showcase", seed: 42 }), await serve({ scenario: "demo", fixture: "showcase", seed: 42 }), await serve({ scenario: "demo", fixture: "showcase" })];
  expect(again.showcase).toEqual(named.showcase);
  expect(Number.isInteger(drawn.showcase?.seed)).toBe(true);
  expect((await serve({ scenario: "demo" })).showcase).toBeUndefined();
});

type Trace = { text: string[]; deflated: number; parts: number; largestPart: number; largestChunk: number; terminalKinds: number[] };
const emptyTrace = (): Trace => ({ text: [], deflated: 0, parts: 0, largestPart: 0, largestChunk: 0, terminalKinds: [] });

function within<T>(label: string, work: Promise<T>): Promise<T> {
  let timer: ReturnType<typeof setTimeout>;
  const late = new Promise<never>((_, reject) => { timer = setTimeout(() => reject(new Error(`${label}: WAIT_MS=${WAIT_MS} elapsed`)), WAIT_MS); });
  return Promise.race([work, late]).finally(() => clearTimeout(timer));
}

function traced(trace: Trace) {
  return (url: string, protocols: string[]): SocketLike => {
    const native = new WebSocket(url, protocols);
    const socket: SocketLike = {
      get binaryType() { return "arraybuffer" as const; }, set binaryType(value: "arraybuffer") { native.binaryType = value; },
      get readyState() { return native.readyState; },
      onopen: null, onmessage: null, onclose: null, onerror: null,
      send: data => native.send(data),
      close: (code, reason) => native.close(code, reason),
    };
    native.onopen = () => socket.onopen?.();
    native.onclose = event => socket.onclose?.({ code: event.code, reason: event.reason });
    native.onerror = () => socket.onerror?.();
    native.onmessage = event => {
      const data = event.data as string | ArrayBuffer;
      const record = (text: string) => {
        trace.text.push(text);
        if (!text.startsWith('{"t":"part"')) return;
        trace.parts++;
        trace.largestPart = Math.max(trace.largestPart, Buffer.byteLength(text));
        trace.largestChunk = Math.max(trace.largestChunk, Buffer.byteLength((JSON.parse(text) as { chunk: string }).chunk));
      };
      if (typeof data === "string") record(data);
      else if (new DataView(data).getUint8(0) === 3) { trace.deflated++; record(inflateRawSync(Buffer.from(data, 5)).toString("utf8")); }
      else trace.terminalKinds.push(new DataView(data).getUint8(0));
      socket.onmessage?.({ data });
    };
    return socket;
  };
}

async function serve(options: MockServerOptions): Promise<MockServer> {
  const server = await startMockServer(options);
  cleanups.push(() => server.close());
  return server;
}

async function connect(server: MockServer, options: { app: string; features?: string[]; compress?: boolean; trace?: Trace } = { app: "minicode" }): Promise<Connector> {
  const trace = options.trace ?? emptyTrace();
  const remote = server.url.replace("127.0.0.1", "mock.test");
  const connector = createConnector({
    openSocket: (url, protocols) => traced(trace)(url.replace("mock.test", "127.0.0.1"), protocols),
    connectInfo: async () => ({ url: options.compress ? remote : server.url, ticket: server.ticket }),
    client: { id: `wire-${options.app}`, name: "Mock wire test", kind: "desktop", app: options.app },
    features: options.features ?? ["binary", "terminal-v1", "gateway-stream-v1", "session-append-v1"],
    compress: options.compress,
  });
  cleanups.push(() => connector.close());
  await within("welcome", new Promise<void>(resolve => {
    if (connector.status.kind === "open") resolve();
    const stop = connector.onStatus(status => { if (status.kind === "open") { stop(); resolve(); } });
  }));
  return connector;
}

function snapshotOf<T extends TopicName>(source: Pick<HostDataSource, "subscribe">, topic: T, params: TopicParams<T>): Promise<Parameters<SubscriptionHandlers<T>["snapshot"]>[0]> {
  return within(`${topic} snapshot`, new Promise((resolve, reject) => {
    const subscription = source.subscribe(topic, params, {
      snapshot(data) { subscription.close(); resolve(data); },
      event() {},
      end(reason) { reject(new Error(`${topic} ended ${reason}`)); },
    });
  }));
}

function minibotReference(state: string) {
  const setup = mockWorld(state, { onboardFirstRun: true });
  const hosts = Object.fromEntries(setup.machines.map(entry => [entry.environmentId, createMockHost({ scenario: entry.scenario, scheduler: createRealScheduler(), environmentId: entry.environmentId, app: entry.app, accounts: entry.accounts })]));
  const started = setup.start(hosts, setup.appOverlay ? home => minibotOverlay(state, home).overlay : undefined);
  const through = (world: MockWorld): Pick<HostDataSource, "subscribe" | "call"> => ({
    subscribe: (topic, params, handlers) => world.subscribe("atlas", topic, params, handlers, forwarded => hosts.atlas.subscribe(topic, params, forwarded as never)),
    call: ((method, params, options) => world.call("atlas", method, params, options?.commandId, () => hosts.atlas.call(method, params, options))) as HostDataSource["call"],
  });
  return started.then(world => ({ world, host: through(world), hosts }));
}

it("serves project identity and queue moves through the native wire", async () => {
  const server = await serve({ scenario: "demo", clock: "manual" });
  const connector = await connect(server);
  const projectId = (await connector.call("projects.list", {}))[0].id;
  await connector.call("projects.update", { projectId, identity: "icon", icon: "rocket" });
  expect((await connector.call("projects.list", {})).find(p => p.id === projectId)).toMatchObject({ identity: "icon", icon: "rocket" });
  await expect(connector.call("projects.update", { projectId, icon: "Rocket!" })).rejects.toMatchObject({ wire: { reason: "invalid_params" } });
  const { sessionId } = await connector.call("sessions.create", { projectId, harness: "claude", model: "claude:opus-5-5", runtimeMode: "supervised" }, { commandId: "create-move" });
  await connector.call("sessions.send", { sessionId, text: "Hold the active turn" }, { commandId: "active" });
  for (const id of ["a", "b", "c"]) await connector.call("sessions.queue", { sessionId, text: id, followUp: "queue" }, { commandId: id });
  const order = async () => {
    const sync = await snapshotOf(connector, "session", { sessionId });
    if (sync.kind !== "snapshot") throw new Error(`Expected snapshot, got ${sync.kind}`);
    return sync.value.session.queuedMessages?.map(q => q.id);
  };
  await connector.call("sessions.queue.move", { sessionId, queueId: "c", beforeQueueId: "a" });
  expect(await order()).toEqual(["c", "a", "b"]);
  await connector.call("sessions.queue.move", { sessionId, queueId: "c" });
  expect(await order()).toEqual(["a", "b", "c"]);
  await expect(connector.call("sessions.queue.move", { sessionId, queueId: "missing" })).rejects.toMatchObject({ wire: { code: "not_found" } });
});

function stable(session: HostSession) {
  const blocks = (session.session.blocks ?? []).map(block => ({ id: block.id, role: block.role, ...("text" in block ? { text: block.text } : {}) }));
  return { title: session.session.title, status: session.status, blocks };
}

describe("minicode demo over the wire", () => {
  it("serves the in-process welcome and sessions.list snapshot", async () => {
    const server = await serve({ scenario: "demo" });
    const connector = await connect(server, { app: "minicode" });
    const local = createMockHost({ scenario: "demo", scheduler: createRealScheduler(), app: "minicode" });
    await within("local open", new Promise<void>(resolve => { const stop = local.onStatus(status => { if (status.kind === "open") { stop(); resolve(); } }); }));
    const open = (welcome: Welcome) => ({ ...welcome, t: undefined, connectionId: undefined });
    expect(connector.status.kind === "open" && open(connector.status.welcome)).toEqual(local.status.kind === "open" && open(local.status.welcome));
    const params = { projectId: "project-atlas" };
    const wire = await snapshotOf(connector, "sessions.list", params);
    expect(wire).toEqual(await snapshotOf(local, "sessions.list", params));
    expect(Array.isArray(wire) && wire.length).toBeGreaterThan(0);
  });

  it("delivers a 3 MB session snapshot intact through parts and deflate", async () => {
    const server = await serve({ scenario: "demo" });
    const trace: Trace = emptyTrace();
    const connector = await connect(server, { app: "minicode", compress: true, trace });
    const texts = Array.from({ length: 6 }, (_, round) => Array.from({ length: 200_000 }, (_, index) => ['"', "\n", "😀", `é${round}`][index % 4]).join(""));
    for (const text of texts) {
      await connector.call("sessions.send", { sessionId: "session-rich", text });
      await connector.call("sessions.cancel", { sessionId: "session-rich" });
    }
    const sync = await snapshotOf(connector, "session", { sessionId: "session-rich" }) as SessionSync;
    if (sync.kind !== "snapshot") throw new Error(`expected a snapshot, got ${sync.kind}`);
    const sent = (sync.value.session.blocks ?? []).filter(block => block.role === "user").map(block => "text" in block ? block.text : "").slice(-6);
    expect(sent).toEqual(texts);
    expect(Buffer.byteLength(JSON.stringify(sync))).toBeGreaterThan(3_000_000);
    expect(trace.parts).toBeGreaterThan(5);
    expect(trace.largestChunk).toBeLessThanOrEqual(512 * 1024);
    expect(trace.largestPart).toBeLessThanOrEqual(4 * 1024 * 1024);
    expect(trace.deflated).toBeGreaterThan(trace.parts);
  });

  it("streams a terminal burst as ordered binary output frames", async () => {
    const server = await serve({ scenario: "demo" });
    const trace: Trace = emptyTrace();
    const connector = await connect(server, { app: "minicode", trace });
    const [project] = await connector.call("projects.list", {});
    const { terminalId } = await connector.call("terminals.create", { cwd: project.cwd, cols: 80, rows: 24 });
    const units = [new TextEncoder().encode("x".repeat(150_000)), ...Array.from({ length: 40 }, (_, index) => new TextEncoder().encode(`u${index}`))];
    const expected = Buffer.concat(units).toString("latin1");
    const received: { offset: number; bytes: Uint8Array }[] = [];
    let echoed = "";
    await within("terminal echo", new Promise<void>(resolve => {
      let seq = 0;
      const subscription = connector.subscribe("terminal", { terminalId, inputStream: "wire-burst" }, {
        snapshot() { for (const unit of units) subscription.input(unit, { seq: ++seq }); },
        event() {},
        replay() {},
        output(offset, bytes) {
          received.push({ offset, bytes });
          echoed += Buffer.from(bytes).toString("latin1");
          if (echoed.endsWith(expected)) { subscription.close(); resolve(); }
        },
      });
    }));
    for (let index = 1; index < received.length; index++) expect(received[index].offset).toBe(received[index - 1].offset + received[index - 1].bytes.length);
    expect(trace.terminalKinds.filter(kind => kind === 1).length).toBeGreaterThanOrEqual(received.length);
    expect(Math.max(...received.map(entry => entry.bytes.length))).toBeLessThanOrEqual(64 * 1024);
    expect(received.length).toBeGreaterThan(40);
  });

  it("refuses a wrong ticket with HTTP 401", async () => {
    const server = await serve({ scenario: "demo" });
    const socket = new NodeSocket(server.url, ["minicode.1", "ticket.wrong"]);
    socket.on("error", () => {});
    const [request, response] = await within("refusal", once(socket, "unexpected-response")) as [{ destroy(): void }, { statusCode: number }];
    request.destroy();
    expect(response.statusCode).toBe(401);
  });

  it("answers a protocol generation it does not speak with bye protocol_mismatch", async () => {
    const server = await serve({ scenario: "demo" });
    const socket = new NodeSocket(server.url, ["minicode.1", `ticket.${server.ticket}`]);
    await within("open", once(socket, "open"));
    socket.send(JSON.stringify({ t: "hello", protocol: PROTOCOL_GENERATION - 1, client: { id: "old", name: "Old", kind: "desktop" } }));
    const [data] = await within("bye", once(socket, "message")) as [Buffer];
    const [code] = await within("close", once(socket, "close")) as [number];
    expect(JSON.parse(data.toString())).toEqual({ t: "bye", reason: "protocol_mismatch", message: expect.any(String), supported: [PROTOCOL_GENERATION] });
    expect(code).toBe(4426);
  });

  it("round-trips a client request through client.requests and client.respond", async () => {
    const server = await serve({ scenario: "demo" });
    const connector = await connect(server, { app: "minicode" });
    const asked: string[][] = [];
    connector.onClientRequest("editorPreflight", async params => { asked.push(params.paths); return { blockers: params.paths.map(path => ({ kind: "editor" as const, path })) }; });
    const [project] = await connector.call("projects.list", {});
    const created = await connector.call("worktrees.create", { projectId: project.id, branch: "mc/wire-preflight", base: "HEAD" });
    const removal = await connector.call("worktrees.remove", { projectId: project.id, path: created.path, force: false, keepSessions: false });
    expect(asked).toEqual([[created.path]]);
    expect(removal).toMatchObject({ removed: false, reason: "open_editors", detail: `editor: ${created.path}` });
  });
});

describe("minibot states over the wire", () => {
  it("refuses an unknown machine instead of quietly serving Atlas", async () => {
    const server = await serve({ minibot: "home" });
    const socket = new NodeSocket(server.url, ["minicode.1", `ticket.${server.ticket}-unknown`]);
    socket.on("error", () => {});
    const [request, response] = await within("unknown machine refusal", once(socket, "unexpected-response")) as [{ destroy(): void }, { statusCode: number }];
    request.destroy();
    expect(response.statusCode).toBe(401);
  });

  it("serves the browser home worlds full project indexes on both paired machines", async () => {
    const server = await serve({ minibot: "home" });
    const reference = await minibotReference("home");
    for (const machine of ["atlas", "boreal"] as const) {
      const connector = await connect({ ...server, ticket: `${server.ticket}-${machine}` }, { app: "minibot" });
      expect(connector.status.kind === "open" && connector.status.welcome.environmentId).toBe(machine);
      const source = reference.hosts[machine];
      const projects = await connector.call("projects.list", {});
      expect(projects.map(project => project.cwd).sort()).toEqual((await source.call("projects.list", {})).map(project => project.cwd).sort());
      const summaries = async (on: Pick<HostDataSource, "call" | "subscribe">) => {
        const profile = await snapshotOf(on, "minibot.profile", {});
        const groups = await Promise.all((await on.call("projects.list", {})).map(project => snapshotOf(on, "sessions.list", { projectId: project.id })));
        return groups.flatMap(rows => Array.isArray(rows) ? rows : []).filter(row => row.id !== profile.home?.sessionId).map(row => ({ id: row.id, title: row.title, harness: row.harness, archived: row.archived, parent: row.parentSessionId })).sort((a, b) => a.id.localeCompare(b.id));
      };
      const actual = await summaries(connector);
      expect(actual).toEqual(await summaries(source));
      expect(actual.some(row => row.id === "session-rich")).toBe(true);
    }
  });

  it.each([
    ["home", "minibot.profile"],
    ["approval", "session"],
    ["offline", "session"],
  ] as const)("%s serves the in-process mock's %s snapshot", async (state, topic) => {
    const server = await serve({ minibot: state });
    const connector = await connect(server, { app: "minibot" });
    const reference = await minibotReference(state);
    if (topic === "minibot.profile") {
      const wire = await snapshotOf(connector, topic, {}) as MinibotProfile;
      const local = await snapshotOf(reference.host, topic, {}) as MinibotProfile;
      const comparable = ({ updatedAt: _updatedAt, home, ...profile }: MinibotProfile) => ({ ...profile, cwd: home?.cwd });
      expect(comparable(wire)).toEqual(comparable(local));
      expect(wire).toMatchObject({ onboarded: true, home: { sessionId: expect.any(String) } });
      return;
    }
    const params = { sessionId: "session-rich", view: "chat" } as const;
    const [wire, local] = [await snapshotOf(connector, "session", params), await snapshotOf(reference.host, "session", params)] as SessionSync[];
    if (wire.kind !== "snapshot" || local.kind !== "snapshot") throw new Error("expected session snapshots");
    expect(stable(wire.value)).toEqual(stable(local.value));
    if (state === "approval") expect(wire.value.session.blocks?.some(block => block.role === "approval" && !("decided" in block && block.decided))).toBe(true);
  });

  it.each([
    ["subagents", "agents.watching"],
    ["agent-status-question", "agents.watching"],
    ["background-commands", "session"],
  ] as const)("%s serves its overlay's %s snapshot for the home session", async (state, topic) => {
    const server = await serve({ minibot: state });
    const connector = await connect(server, { app: "minibot" });
    const reference = await minibotReference(state);
    const homeOf = async (source: Pick<HostDataSource, "subscribe">) => {
      const profile = await snapshotOf(source, "minibot.profile", {}) as MinibotProfile;
      if (!profile.home) throw new Error(`${state} has no home session`);
      return profile.home.sessionId;
    };
    const [wireHome, localHome] = [await homeOf(connector), reference.world.home?.sessionId ?? await homeOf(reference.host)];
    if (topic === "agents.watching") {
      const [wire, local] = [await snapshotOf(connector, topic, { sessionId: wireHome }), await snapshotOf(reference.host, topic, { sessionId: localHome })];
      const named = (watched: unknown) => JSON.parse(JSON.stringify(watched).replaceAll(wireHome, "HOME").replaceAll(localHome, "HOME"), (key, value) => key === "projectId" ? "PROJECT" : key.endsWith("At") && typeof value === "number" ? "time" : value);
      expect(named(wire)).toEqual(named(local));
      expect(JSON.stringify(wire)).not.toBe('{"sessions":[]}');
      return;
    }
    const params = { sessionId: wireHome, view: "chat" } as const;
    const [wire, local] = [await snapshotOf(connector, "session", params), await snapshotOf(reference.host, "session", { ...params, sessionId: localHome })] as SessionSync[];
    if (wire.kind !== "snapshot" || local.kind !== "snapshot") throw new Error("expected session snapshots");
    expect(stable(wire.value).blocks.map(block => block.role)).toEqual(stable(local.value).blocks.map(block => block.role));
    expect(wire.value.session.backgroundTasks).toEqual(local.value.session.backgroundTasks);
    expect(wire.value.session.backgroundTasks?.length).toBeGreaterThan(0);
  });

  it("uncertain loses the first send's receipt after the daemon committed it", async () => {
    const server = await serve({ minibot: "uncertain" });
    const connector = await connect(server, { app: "minibot" });
    const reference = await minibotReference("uncertain");
    const send = (source: Pick<HostDataSource, "call">) => source.call("sessions.send", { sessionId: "session-rich", text: "Did this arrive?" }, { commandId: "uncertain-wire" });
    await expect(send(connector)).rejects.toMatchObject({ uncertain: true });
    await expect(send(reference.host)).resolves.toBeDefined();
    expect(reference.world.lostReceipt("sessions.send")).toBe(true);
    expect(connector.outbox).toEqual([expect.objectContaining({ commandId: "uncertain-wire", state: "uncertain" })]);
    await within("reconnect", new Promise<void>(resolve => {
      if (connector.status.kind === "open") resolve();
      const stop = connector.onStatus(status => { if (status.kind === "open") { stop(); resolve(); } });
    }));
    const params = { sessionId: "session-rich", view: "chat" } as const;
    const [wire, local] = [await snapshotOf(connector, "session", params), await snapshotOf(reference.host, "session", params)] as SessionSync[];
    if (wire.kind !== "snapshot" || local.kind !== "snapshot") throw new Error("expected session snapshots");
    expect(stable(wire.value).blocks.filter(block => block.role === "user")).toEqual(stable(local.value).blocks.filter(block => block.role === "user"));
    expect(stable(wire.value).blocks.some(block => block.text === "Did this arrive?")).toBe(true);
    await connector.retry("uncertain-wire");
    expect(connector.outbox).toEqual([]);
  });
});

describe("the serve command", () => {
  function run(args: string[]) {
    const child = spawn(process.execPath, ["--import", "tsx", "src/server.ts", ...args], { cwd: PACKAGE, stdio: ["pipe", "pipe", "pipe"] });
    let stdout = "", stderr = "";
    child.stdout.on("data", chunk => { stdout += chunk; });
    child.stderr.on("data", chunk => { stderr += chunk; });
    cleanups.push(() => { if (child.exitCode === null) child.kill("SIGKILL"); });
    const exited = once(child, "exit") as Promise<[number | null, NodeJS.Signals | null]>;
    return { child, exited, output: () => ({ stdout, stderr }) };
  }

  it("prints one url and ticket line, serves it, and exits on SIGTERM with nothing left open", async () => {
    const serving = run(["--", "--minibot", "home"]);
    const line = await within("serve line", new Promise<string>(resolve => serving.child.stdout.on("data", () => { const { stdout } = serving.output(); if (stdout.includes("\n")) resolve(stdout); })));
    const match = /^mock-server url=(ws:\/\/127\.0\.0\.1:\d+\/ws) ticket=([0-9a-f]+)\n$/.exec(line);
    expect(match).not.toBeNull();
    const connector = await connect({ url: match![1], ticket: match![2], close: async () => {} }, { app: "minibot" });
    await expect(connector.call("backend.ping", {})).resolves.toBeDefined();
    connector.close();
    serving.child.kill("SIGTERM");
    expect(await within("exit", serving.exited)).toEqual([0, null]);
    expect(serving.output().stdout.trim().split("\n")).toHaveLength(1);
  });

  function served(serving: ReturnType<typeof run>) {
    return within("serve line", new Promise<string>(resolve => serving.child.stdout.on("data", () => { const { stdout } = serving.output(); if (stdout.includes("\n")) resolve(stdout); })));
  }

  it("with --lifetime stdin, stops and exits 0 once its stdin closes", async () => {
    const serving = run(["--scenario", "demo", "--lifetime", "stdin"]);
    expect(await served(serving)).toMatch(/^mock-server url=/);
    serving.child.stdin.end();
    expect(await within("exit after stdin closed", serving.exited)).toEqual([0, null]);
  });

  it("with --lifetime stdin, still exits 0 on SIGTERM while its stdin stays open", async () => {
    const serving = run(["--scenario", "demo", "--lifetime", "stdin"]);
    expect(await served(serving)).toMatch(/^mock-server url=/);
    serving.child.kill("SIGTERM");
    expect(await within("exit after SIGTERM", serving.exited)).toEqual([0, null]);
  });

  it("accepts only stdin as a lifetime", () => {
    expect(parseArguments(["--scenario", "demo", "--lifetime", "stdin"])).toEqual({ scenario: "demo", lifetime: "stdin" });
    expect(() => parseArguments(["--scenario", "demo", "--lifetime", "forever"])).toThrow("--lifetime supports only stdin");
  });

  it("exits 2 naming the known states for an unknown minibot state", async () => {
    const serving = run(["--minibot", "no-such-state"]);
    expect(await within("exit", serving.exited)).toEqual([2, null]);
    expect(serving.output().stderr).toMatch(/^unknown minibot state no-such-state; known: .*\bhome, .*\bapproval, /);
  });
});

it("serves the controlled due-reminder notification over the daemon protocol", async () => {
  const server = await serve({ scenario: "demo", fixture: "due-reminder" });
  const connector = await connect(server, { app: "minicode" });
  const reminders = await connector.call("reminders.list", {});
  expect(reminders).toHaveLength(1);
  expect(reminders[0].firedAt).toBe(reminders[0].dueAt);
  const notifications = await snapshotOf(connector, "notifications", {});
  expect(notifications.find(row => row.kind === "reminder")).toMatchObject({ sessionId: reminders[0].sessionId, createdAt: reminders[0].dueAt });
});

describe("mock.fault", () => {
  const refusal = { code: "internal", reason: "project_membership_unreadable", message: "cannot decode setting projects.unlisted", retryable: false, uncertain: false } as const;
  async function controller(server: MockServer) {
    const socket = new NodeSocket(server.url, ["minicode.1", `ticket.${server.ticket}`]);
    cleanups.push(() => socket.close());
    await within("control open", once(socket, "open"));
    socket.send(JSON.stringify({ t: "hello", protocol: PROTOCOL_GENERATION, client: { id: "fault-control", name: "Fault control", kind: "desktop" } }));
    await within("control welcome", once(socket, "message"));
    let next = 0;
    return (params: Record<string, unknown>) => new Promise<unknown>((resolve, reject) => {
      const id = ++next;
      const answer = (data: Buffer) => {
        const frame = JSON.parse(data.toString()) as { t: string; id?: number; ok?: unknown; err?: { code: string; message: string } };
        if (frame.t !== "res" || frame.id !== id) return;
        socket.off("message", answer);
        if (frame.err) reject({ wire: frame.err }); else resolve(frame.ok);
      };
      socket.on("message", answer);
      socket.send(JSON.stringify({ t: "req", id, method: "mock.fault", params }));
    });
  }
  async function served() {
    const server = await serve({ scenario: "demo" });
    return { connector: await connect(server), fault: await controller(server) };
  }
  const outcome = (work: Promise<unknown>) => work.then(() => "answered", (error: { wire?: { code: string; message: string } }) => error.wire ? `${error.wire.code}: ${error.wire.message}` : String(error));

  it("keeps the real held-send wire state until its manual clock reaches the Undo deadline", async () => {
    const server = await serve({ scenario: "demo", clock: "manual" });
    const connector = await connect(server), fault = await controller(server);
    await connector.call("sessions.configure", { sessionId: "session-6", harness: "pi", model: "pi:default", runtimeMode: "supervised" });
    await connector.call("sessions.send", { sessionId: "session-6", text: "Controlled Undo", undoMs: 2500 }, { commandId: "controlled-undo" });
    const state = async () => {
      const sync = await snapshotOf(connector, "session", { sessionId: "session-6" }) as SessionSync;
      if (sync.kind !== "snapshot") throw new Error("expected session snapshot");
      return sync.value;
    };
    expect((await state()).session.sending).toMatchObject([{ id: "controlled-undo", text: "Controlled Undo" }]);
    await fault({ action: "advance", milliseconds: 2499 });
    expect((await state()).session.sending).toMatchObject([{ id: "controlled-undo" }]);
    await fault({ action: "advance", milliseconds: 1 });
    const running = await state();
    expect(running.session.sending).toEqual([]);
    expect(running.status).toBe("running");
    expect(await outcome(fault({ action: "advance", milliseconds: -1 }))).toContain("nonnegative safe integer, not -1");
    expect(await outcome(fault({ action: "advance", milliseconds: 0.5 }))).toContain("nonnegative safe integer, not 0.5");
    expect(await outcome(fault({ action: "advance", milliseconds: Number.MAX_SAFE_INTEGER }))).toContain(`advance=${Number.MAX_SAFE_INTEGER}; request a smaller advance`);
  });

  it("answers the next N calls of one method with the given wire error, then forwards again", async () => {
    const { connector, fault } = await served();
    await fault({ action: "fail", method: "projects.list", error: refusal, times: 2 });
    const answers = [];
    for (let call = 0; call < 3; call++) answers.push(await within("projects.list", outcome(connector.call("projects.list", {}))));
    expect(answers).toEqual([`internal: ${refusal.message}`, `internal: ${refusal.message}`, "answered"]);
    expect(await within("backend.ping", outcome(connector.call("backend.ping", {})))).toBe("answered");
  });

  it("holds a method's calls until release, while other methods still answer", async () => {
    const { connector, fault } = await served();
    await fault({ action: "hold", method: "projects.list" });
    let settled = false;
    const held = connector.call("projects.list", {}).then(projects => { settled = true; return projects; });
    expect(await within("backend.ping", outcome(connector.call("backend.ping", {})))).toBe("answered");
    expect(settled).toBe(false);
    await fault({ action: "release", method: "projects.list" });
    expect((await within("released projects.list", held)).length).toBeGreaterThan(0);
    expect(await within("later projects.list", outcome(connector.call("projects.list", {})))).toBe("answered");
  });

  it("ends a matching subscription with the given error and leaves other parameters alone", async () => {
    const { connector, fault } = await served();
    const limit = { code: "limit_exceeded", message: "too many subscriptions subscriptions=1024, asked for 1025", retryable: false, uncertain: false } as const;
    await fault({ action: "fail", topic: "sessions.list", match: { projectId: "project-atlas" }, error: limit, end: "limit_exceeded" });
    const ended = await within("refused sessions.list", new Promise<{ reason: string; error?: string }>(resolve => {
      let error: string | undefined;
      connector.subscribe("sessions.list", { projectId: "project-atlas" }, {
        snapshot() { resolve({ reason: "snapshot" }); },
        event() {},
        error(wire) { error = wire.message; },
        end(reason) { resolve({ reason, error }); },
      });
    }));
    expect(ended).toEqual({ reason: "limit_exceeded", error: limit.message });
    expect(await snapshotOf(connector, "sessions.list", { projectId: "project-minicode" })).toBeTruthy();
  });

  it("ends a live matching subscription after its snapshot with the given error, leaving the others open", async () => {
    const { connector, fault } = await served();
    const follow = (projectId: string) => {
      const seen = { snapshots: 0, ended: undefined as { reason: string; error?: string } | undefined };
      let error: string | undefined;
      const subscription = connector.subscribe("sessions.list", { projectId }, {
        snapshot() { seen.snapshots++; },
        event() {},
        error(wire) { error = wire.message; },
        end(reason) { seen.ended = { reason, error }; },
      });
      cleanups.push(() => subscription.close());
      return seen;
    };
    const until = (what: string, done: () => boolean) => within(what, new Promise<void>(resolve => { const poll = setInterval(() => { if (done()) { clearInterval(poll); resolve(); } }, 10); }));
    const atlas = follow("project-atlas");
    const minicode = follow("project-minicode");
    await until("both snapshots", () => atlas.snapshots > 0 && minicode.snapshots > 0);
    await fault({ action: "end", topic: "sessions.list", match: { projectId: "project-atlas" }, error: refusal });
    await until("atlas ends", () => atlas.ended !== undefined);
    expect(atlas.ended).toEqual({ reason: "failed", error: refusal.message });
    expect(await within("backend.ping", outcome(connector.call("backend.ping", {})))).toBe("answered");
    expect(minicode.ended).toBeUndefined();
  });

  it("opens a held topic only once released", async () => {
    const { connector, fault } = await served();
    await fault({ action: "hold", topic: "sessions.list" });
    let snapshots = 0;
    const subscription = connector.subscribe("sessions.list", { projectId: "project-atlas" }, { snapshot() { snapshots++; }, event() {}, end() {} });
    cleanups.push(() => subscription.close());
    expect(await within("backend.ping", outcome(connector.call("backend.ping", {})))).toBe("answered");
    expect(snapshots).toBe(0);
    await fault({ action: "release", topic: "sessions.list" });
    await within("released snapshot", new Promise<void>(resolve => { const poll = setInterval(() => { if (snapshots > 0) { clearInterval(poll); resolve(); } }, 10); }));
  });

  it("refuses a control it cannot follow with bad_request", async () => {
    const { fault } = await served();
    expect(await within("no target", outcome(fault({ action: "hold" })))).toBe("bad_request: mock.fault names exactly one of method or topic");
    expect(await within("no error", outcome(fault({ action: "fail", method: "projects.list" })))).toBe("bad_request: mock.fault fail needs the wire error to answer with");
    expect(await within("bad times", outcome(fault({ action: "fail", method: "projects.list", error: refusal, times: 0 })))).toBe("bad_request: mock.fault fail times is a whole number of at least 1, not 0");
    expect(await outcome(fault({ action: "advance", milliseconds: 1 }))).toContain("requires a server started with --clock manual");
  });

  it("drop closes every other client's socket and refuses its redials until release, counting them", async () => {
    const server = await serve({ scenario: "demo" });
    const fault = await controller(server);
    const dial = () => {
      const socket = new NodeSocket(server.url, ["minicode.1", `ticket.${server.ticket}`]);
      cleanups.push(() => { if (socket.readyState === NodeSocket.OPEN) socket.close(); });
      return socket;
    };
    const app = dial();
    await within("app open", once(app, "open"));
    const dropped = once(app, "close");
    expect(await within("drop", fault({ action: "drop" }))).toEqual({});
    await within("the app's socket closes", dropped);
    const [, response] = await within("a redial is refused", once(dial(), "unexpected-response")) as [unknown, { statusCode: number }];
    expect(response.statusCode).toBe(503);
    expect(await within("dials", fault({ action: "dials" }))).toEqual({ refused: 1 });
    expect(await within("release", fault({ action: "release" }))).toEqual({ refused: 1 });
    await within("a redial after release opens", once(dial(), "open"));
    expect(await within("dials after release", fault({ action: "dials" }))).toEqual({ refused: 0 });
  });
});

describe("device token upgrades", () => {
  const TOKEN = "synthetic-device-token";
  const ticketed = (server: MockServer) => new NodeSocket(server.url, ["minicode.1", `ticket.${server.ticket}`]);
  const bearing = (server: MockServer, token: string, protocols = ["minicode.1"]) => new NodeSocket(server.url, protocols, { headers: { Authorization: `Bearer ${token}` } });
  async function welcomed(socket: NodeSocket): Promise<Welcome> {
    await within("open", once(socket, "open"));
    socket.send(JSON.stringify({ t: "hello", protocol: PROTOCOL_GENERATION, client: { id: "token-test", name: "Token test", kind: "desktop" } }));
    const [data] = await within("welcome", once(socket, "message")) as [Buffer];
    socket.close();
    return JSON.parse(data.toString()) as Welcome;
  }
  async function refused(socket: NodeSocket): Promise<number> {
    socket.on("error", () => {});
    const [request, response] = await within("refusal", once(socket, "unexpected-response")) as [{ destroy(): void }, { statusCode: number }];
    request.destroy();
    return response.statusCode;
  }

  it("parses --device-upgrade with a non-empty token for either world", () => {
    expect(parseArguments(["--scenario", "demo", "--device-upgrade", TOKEN])).toEqual({ scenario: "demo", deviceUpgrade: TOKEN });
    expect(parseArguments(["--minibot", "home", "--device-upgrade", TOKEN])).toEqual({ minibot: "home", deviceUpgrade: TOKEN });
    expect(() => parseArguments(["--scenario", "demo", "--device-upgrade", ""])).toThrow("non-empty synthetic token");
  });

  it("refuses every token upgrade and names no device-upgrade-v1 by default", async () => {
    const server = await serve({ scenario: "demo" });
    expect(await refused(bearing(server, TOKEN))).toBe(401);
    expect((await welcomed(ticketed(server))).capabilities).not.toContain("device-upgrade-v1");
  });

  it("admits only its token beside minicode.1 without a ticket, and every welcome names device-upgrade-v1", async () => {
    const server = await serve({ scenario: "demo", deviceUpgrade: TOKEN });
    expect((await welcomed(bearing(server, TOKEN))).capabilities).toContain("device-upgrade-v1");
    expect((await welcomed(ticketed(server))).capabilities).toContain("device-upgrade-v1");
    expect(await refused(bearing(server, "wrong-token"))).toBe(401);
    expect(await refused(bearing(server, TOKEN, ["minicode.1", `ticket.${server.ticket}`]))).toBe(401);
  });
});

it("serves the visuals fixture: one session per block family and Mermaid kind, each visual where its turn put it", async () => {
  expect(parseArguments(["--scenario", "demo", "--fixture", "visuals"])).toEqual({ scenario: "demo", fixture: "visuals" });
  expect(() => parseArguments(["--scenario", "stress", "--fixture", "visuals"])).toThrow("with --scenario demo");
  const server = await serve({ scenario: "demo", fixture: "visuals" });
  const connector = await connect(server);
  const shown = await snapshotOf(connector, "session", { sessionId: "visual-row" });
  if (shown.kind !== "snapshot") throw new Error(`Expected snapshot, got ${shown.kind}`);
  expect(shown.value.session.blocks?.map(block => block.role)).toEqual(["user", "assistant", "visual"]);
  const many = await snapshotOf(connector, "session", { sessionId: "visual-many" });
  if (many.kind !== "snapshot") throw new Error(`Expected snapshot, got ${many.kind}`);
  expect(many.value.session.blocks?.map(block => block.role)).toEqual(["user", "visual", "assistant", "visual", "visual"]);
  const diagram = await snapshotOf(connector, "session", { sessionId: "mermaid-sequence" });
  if (diagram.kind !== "snapshot") throw new Error(`Expected snapshot, got ${diagram.kind}`);
  expect(diagram.value.session.blocks?.some(block => block.role === "assistant" && typeof block.text === "string" && block.text.includes("```mermaid\nsequenceDiagram"))).toBe(true);
});
