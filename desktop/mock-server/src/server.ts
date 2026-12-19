import { randomBytes, randomInt } from "node:crypto";
import { createServer, type IncomingMessage } from "node:http";
import type { AddressInfo } from "node:net";
import { pathToFileURL } from "node:url";
import { WebSocketServer, WebSocket, type RawData } from "ws";
import { HostError, type HostDataSource, type HostStatus, type Subscription } from "@minicode/host";
import { createMockHost, dueReminderFixture, parseScenario, type ScenarioName } from "@minicode/host/mock";
import { createShowcase, type Showcase } from "@minicode/host/showcase";
import { minibotOverlay } from "./minibot-overlays/index";
import { mockWorld, UnknownMockWorldState, type MockWorld, type MockWorldHandlers, type MockWorldMachineId } from "@minicode/minibot/mockWorld";
import { PROTOCOL_GENERATION } from "@minicode/protocol";
import type { ByeReason, ClientRequestName, ClientRespondParams, EndReason, MethodName, PendingClientRequest, TopicName, Welcome, WireError } from "@minicode/protocol";
import { FAULT_METHOD, faults } from "./faults";
import { createScheduler, type StoppableScheduler } from "./scheduler";
import { decodeInput, deflateText, DEFLATE_THRESHOLD_BYTES, KIND_TERMINAL_OUTPUT, KIND_TERMINAL_REPLAY, terminalFrames, textMessages } from "./wire";

export const SUBPROTOCOL = "minicode.1";
const DEVICE_UPGRADE = "device-upgrade-v1";
const RESERVED_PORTS = [3784, 3785];
const SEEDS = 10_000;
const CLIENT_REQUEST_KINDS = Object.keys({ editorPreflight: true, "ssh.prompt": true } satisfies Record<ClientRequestName, true>) as ClientRequestName[];
const CLOSE = { hello: 4400, protocol: 4426, shutdown: 1001, lostReceipt: 1011, dropped: 1012 } as const;

export class MockServerUsageError extends Error {}

export type MockServerOptions = ({ scenario: ScenarioName; workspace?: string; fixture?: "due-reminder" | "visuals" | "showcase"; seed?: number; clock?: "manual" } | { minibot: string; machine?: MockWorldMachineId; fixture?: "onboarded" }) & { deviceUpgrade?: string };
export type MockServer = { url: string; ticket: string; showcase?: Pick<Showcase, "seed" | "suggestions">; close(): Promise<void> };
export type ServeArguments = MockServerOptions & { lifetime?: "stdin" };
type Served = { host: HostDataSource; hosts?: Readonly<Record<string, HostDataSource>>; machine: string; scheduler: StoppableScheduler; world?: MockWorld; showcase?: Pick<Showcase, "seed" | "suggestions"> };

function opened(host: HostDataSource): Promise<Welcome> {
  const welcome = (status: HostStatus) => status.kind === "open" ? status.welcome : undefined;
  const now = welcome(host.status);
  if (now) return Promise.resolve(now);
  return new Promise(resolve => {
    const stop = host.onStatus(status => { const value = welcome(status); if (value) { stop(); resolve(value); } });
  });
}

async function serve(options: MockServerOptions): Promise<Served> {
  if ("scenario" in options) {
    if (options.fixture === "due-reminder") {
      if (options.clock) throw new MockServerUsageError("--clock manual requires --scenario without --fixture; due-reminder owns its clock");
      const { host, scheduler } = dueReminderFixture(options.workspace);
      return { host, machine: "local", scheduler };
    }
    const scheduler = createScheduler(1, options.clock);
    if (options.fixture === "showcase") {
      const showcase = createShowcase({ seed: options.seed ?? randomInt(SEEDS), now: scheduler.now() });
      return { host: createMockHost({ scenario: options.scenario, scheduler, app: "minicode", showcase }), machine: "local", scheduler, showcase: { seed: showcase.seed, suggestions: showcase.suggestions } };
    }
    return { host: createMockHost({ scenario: options.scenario, workspace: options.workspace, scheduler, app: "minicode", visuals: options.fixture === "visuals" }), machine: "local", scheduler };
  }
  const setup = mockWorld(options.minibot, { onboardFirstRun: true, onboardedHome: options.fixture === "onboarded" });
  const machine = options.machine ?? "atlas";
  if (!setup.machines.some(entry => entry.environmentId === machine))
    throw new MockServerUsageError(`minibot state ${options.minibot} has no machine ${machine}; its machines: ${setup.machines.map(entry => entry.environmentId).join(", ")}`);
  const scheduler = createScheduler(setup.playback);
  const hosts = Object.fromEntries(setup.machines.map(entry => [entry.environmentId, createMockHost({ scenario: entry.scenario, scheduler, environmentId: entry.environmentId, app: entry.app, accounts: entry.accounts })]));
  const world = await setup.start(hosts, setup.appOverlay ? home => minibotOverlay(options.minibot, home).overlay : undefined);
  return { host: hosts[machine], hosts, machine, scheduler, world };
}

function wireError(error: unknown): WireError {
  if (error instanceof HostError && error.wire) return error.wire;
  return { code: "internal", message: error instanceof Error ? error.message : String(error), retryable: false, uncertain: false };
}

function hostError(wire: WireError): HostError {
  return new HostError(wire.message, { wire });
}

function afterMockReask(): Promise<void> {
  return new Promise(resolve => setTimeout(() => setTimeout(resolve, 0), 0));
}

function offeredProtocols(request: IncomingMessage): string[] {
  return String(request.headers["sec-websocket-protocol"] ?? "").split(",").map(entry => entry.trim()).filter(Boolean);
}

type PendingRequest = { data: PendingClientRequest; answer?: { resolve(value: unknown): void; reject(error: HostError): void }; refused?: WireError; expiry: NodeJS.Timeout };

function clientRequests(host: HostDataSource) {
  const pending = new Map<string, PendingRequest>();
  const watchers = new Set<() => void>();
  let revision = 0;
  const publish = () => { revision++; for (const watcher of watchers) watcher(); };
  const remove = (id: string) => { const entry = pending.get(id); if (!entry) return; clearTimeout(entry.expiry); pending.delete(id); publish(); };
  for (const kind of CLIENT_REQUEST_KINDS) {
    host.onClientRequest(kind, (params, context) => new Promise((resolve, reject) => {
      const answer = { resolve: resolve as (value: unknown) => void, reject };
      const known = pending.get(context.requestId);
      if (known) { known.answer = answer; known.refused = context.refused; return; }
      pending.set(context.requestId, {
        data: { requestId: context.requestId, kind, params, expiresAt: context.expiresAt }, answer,
        expiry: setTimeout(() => remove(context.requestId), Math.max(0, context.expiresAt - Date.now())),
      });
      publish();
    }));
  }
  return {
    snapshot: () => ({ value: { requests: [...pending.values()].map(entry => entry.data) }, cursor: String(revision) }),
    watch(watcher: () => void) { watchers.add(watcher); return () => { watchers.delete(watcher); }; },
    async respond(params: ClientRespondParams): Promise<Record<string, never>> {
      const entry = pending.get(params.requestId);
      const answer = entry?.answer;
      if (!entry || !answer) throw hostError({ code: "not_found", reason: "unknown_request", message: `No pending client request ${params.requestId}`, retryable: false, uncertain: false });
      entry.answer = undefined;
      if ("error" in params) { remove(params.requestId); answer.reject(hostError(params.error)); return {}; }
      answer.resolve(params.result);
      await afterMockReask();
      if (entry.answer && entry.refused) throw hostError(entry.refused);
      remove(params.requestId);
      return {};
    },
    close() { for (const entry of pending.values()) clearTimeout(entry.expiry); pending.clear(); watchers.clear(); },
  };
}

type Frame = Record<string, unknown> & { t?: unknown; id?: unknown };

export async function startMockServer(options: MockServerOptions): Promise<MockServer> {
  const served = await serve(options);
  const advertised = (welcome: Welcome): Welcome => options.deviceUpgrade === undefined ? welcome : { ...welcome, capabilities: [...welcome.capabilities, DEVICE_UPGRADE].sort() };
  const contexts = new Map(await Promise.all(Object.entries(served.hosts ?? { [served.machine]: served.host }).map(async ([machine, host]) => [machine, { served: { ...served, host, machine }, welcome: advertised(await opened(host)), requests: clientRequests(host) }] as const)));
  const fault = faults(served.scheduler.advance);
  const ticket = randomBytes(16).toString("hex");
  const credentials = new Map([[ticket, contexts.get(served.machine)!]]);
  for (const [machine, context] of contexts) credentials.set(`${ticket}-${machine}`, context);
  const credential = (request: IncomingMessage) => offeredProtocols(request).find(value => value.startsWith("ticket."))?.slice("ticket.".length) ?? "";
  const bearer = (request: IncomingMessage) => request.headers.authorization;
  const admitted = (request: IncomingMessage) => {
    const offered = offeredProtocols(request);
    const tickets = offered.filter(entry => entry.startsWith("ticket."));
    if (!offered.includes(SUBPROTOCOL)) return false;
    if (bearer(request) === undefined) return tickets.length === 1 && credentials.has(credential(request));
    return options.deviceUpgrade !== undefined && tickets.length === 0 && bearer(request) === `Bearer ${options.deviceUpgrade}`;
  };
  const sockets = new Set<WebSocket>();
  let connections = 0;
  const http = createServer((_, response) => { response.writeHead(404, { Connection: "close" }).end(); });
  const wss = new WebSocketServer({
    server: http, path: "/ws",
    handleProtocols: protocols => protocols.has(SUBPROTOCOL) ? SUBPROTOCOL : false,
    verifyClient: (info, accept) => {
      if (!admitted(info.req)) accept(false, 401, "Unauthorized", { Connection: "close" });
      else if (!fault.admits()) accept(false, 503, "Service Unavailable", { Connection: "close" });
      else accept(true);
    },
  });
  wss.on("connection", (socket, request) => {
    sockets.add(socket);
    const context = bearer(request) === undefined ? credentials.get(credential(request))! : contexts.get(served.machine)!;
    attach(socket, `c${++connections}`, context.served, context.welcome, context.requests);
  });

  function attach(socket: WebSocket, connectionId: string, served: Served, welcome: Welcome, requests: ReturnType<typeof clientRequests>) {
    let hello: { features: Set<string> } | undefined;
    const calls = new Map<number, AbortController>();
    const subs = new Map<number, { sub?: Subscription }>();
    const multiplexed = () => hello?.features.has("gateway-stream-v1") ?? false;
    const deflate = () => hello?.features.has("deflate-v1") ?? false;
    const binary = () => hello?.features.has("binary") ?? false;
    function send(frame: object, id?: number) {
      if (socket.readyState !== WebSocket.OPEN) return;
      for (const message of textMessages(JSON.stringify(frame), multiplexed(), id))
        socket.send(deflate() && Buffer.byteLength(message) >= DEFLATE_THRESHOLD_BYTES ? deflateText(message) : message);
    }
    function bye(reason: ByeReason, message: string, code: number) {
      send({ t: "bye", reason, message, supported: [PROTOCOL_GENERATION] });
      socket.close(code, message);
    }
    function request(id: number, method: MethodName, params: unknown, env: string | undefined, commandId: string | undefined) {
      if (calls.has(id)) { send({ t: "res", id, err: wireError(hostError({ code: "bad_request", reason: "duplicate_request_id", message: `Request ${id} is still in flight`, retryable: false, uncertain: false })) }, id); return; }
      const abort = new AbortController();
      calls.set(id, abort);
      const forward = () => method === "client.respond" ? requests.respond(params as ClientRespondParams) : served.host.call(method, (params ?? {}) as never, { signal: abort.signal, env, commandId });
      const result = (method as string) === FAULT_METHOD
        ? new Promise(resolve => resolve(fault.control(params, () => { for (const other of sockets) if (other !== socket) other.close(CLOSE.dropped, "Synthetic link drop"); })))
        : fault.call(method, params, env, () => served.world ? served.world.call(served.machine, method, params, commandId, forward) : forward());
      result.then(ok => {
        if (served.world?.lostReceipt(method)) { socket.close(CLOSE.lostReceipt, "Synthetic lost receipt"); return; }
        send({ t: "res", id, ok: ok ?? null }, id);
      }, error => send({ t: "res", id, err: wireError(error) }, id)).finally(() => calls.delete(id));
    }
    function subscribe(id: number, topic: TopicName, params: unknown, cursor: string | undefined, env: string | undefined) {
      subs.get(id)?.sub?.close();
      const entry: { sub?: Subscription } = {};
      subs.set(id, entry);
      let lastError: WireError | undefined;
      const live = () => subs.get(id) === entry;
      const end = (reason: EndReason, resumeCursor?: string) => {
        if (!live()) return;
        subs.delete(id);
        send({ t: "end", id, reason, ...(resumeCursor ? { resumeCursor } : {}), ...(lastError ? { error: lastError } : {}) }, id);
      };
      const bytes = (frames: () => Buffer[]) => {
        if (!live()) return;
        if (!binary()) { lastError = undefined; end("failed"); entry.sub?.close(); return; }
        for (const frame of frames()) socket.send(frame);
      };
      const handlers: MockWorldHandlers<TopicName> = {
        snapshot: (data, at) => { if (live()) { lastError = undefined; send({ t: "snap", id, data, cursor: at }, id); } },
        event: (data, at) => { if (live()) send({ t: "evt", id, data, cursor: at }, id); },
        end,
        error: error => { lastError = error; },
        output: (offset, chunk) => bytes(() => terminalFrames(KIND_TERMINAL_OUTPUT, id, chunk, offset)),
        replay: chunk => bytes(() => terminalFrames(KIND_TERMINAL_REPLAY, id, chunk)),
      };
      const open = (forwarded: MockWorldHandlers<TopicName>) => topic === "client.requests"
        ? clientRequestFeed(forwarded)
        : served.host.subscribe(topic, (params ?? {}) as never, forwarded as never, { cursor, env });
      const opening = () => served.world ? served.world.subscribe(served.machine, topic, params as never, handlers, open) : open(handlers);
      fault.watch({ topic, params, env, alive: live, finish(error, reason) { lastError = error; entry.sub?.close(); end(reason); } });
      const verdict = fault.subscribe(topic, params, env, () => { if (live()) entry.sub = opening(); });
      if (verdict === undefined) { entry.sub = opening(); return; }
      entry.sub = { close() {}, restart() {}, input() {} };
      if (verdict !== "held") queueMicrotask(() => { lastError = verdict.error; end(verdict.end); });
    }
    function clientRequestFeed(handlers: MockWorldHandlers<TopicName>): Subscription {
      const deliver = (first: boolean) => { const { value, cursor } = requests.snapshot(); (first ? handlers.snapshot : handlers.event)(value as never, cursor); };
      const stop = requests.watch(() => deliver(false));
      deliver(true);
      return { close: stop, restart: () => deliver(true), input() {} };
    }
    function text(raw: string) {
      let frame: Frame;
      try { frame = JSON.parse(raw) as Frame; } catch { bye("invalid_frame", "Frame is not JSON", CLOSE.hello); return; }
      if (!frame || typeof frame !== "object") { bye("invalid_frame", "Frame is not an object", CLOSE.hello); return; }
      if (!hello) {
        if (frame.t !== "hello") { bye("hello_required", "The first frame must be hello", CLOSE.hello); return; }
        if (frame.protocol !== PROTOCOL_GENERATION) { bye("protocol_mismatch", `This daemon speaks protocol ${PROTOCOL_GENERATION}`, CLOSE.protocol); return; }
        hello = { features: new Set(Array.isArray(frame.features) ? frame.features.filter((entry): entry is string => typeof entry === "string") : []) };
        send({ t: "welcome", ...welcome, connectionId });
        return;
      }
      const id = frame.id;
      switch (frame.t) {
        case "hello": bye("duplicate_hello", "A second hello on this connection", CLOSE.hello); return;
        case "req":
          if (typeof id !== "number") { bye("invalid_frame", "A req needs an integer id", CLOSE.hello); return; }
          if (typeof frame.method !== "string") { send({ t: "res", id, err: wireError(hostError({ code: "bad_request", reason: "invalid_frame", message: "A req needs a method", retryable: false, uncertain: false })) }, id); return; }
          request(id, frame.method as MethodName, frame.params, frame.env as string | undefined, frame.commandId as string | undefined);
          return;
        case "cancel": if (typeof id === "number") calls.get(id)?.abort(); return;
        case "sub":
          if (typeof id !== "number") { bye("invalid_frame", "A sub needs an integer id", CLOSE.hello); return; }
          subscribe(id, frame.topic as TopicName, frame.params, frame.cursor as string | undefined, frame.env as string | undefined);
          return;
        case "unsub": if (typeof id === "number") { const unsubscribed = subs.get(id); subs.delete(id); unsubscribed?.sub?.close(); } return;
        default: bye("invalid_frame", `Unknown frame ${String(frame.t)}`, CLOSE.hello);
      }
    }
    socket.on("message", (data: RawData, isBinary: boolean) => {
      const buffer = Array.isArray(data) ? Buffer.concat(data) : Buffer.from(data as ArrayBuffer);
      if (!isBinary) { text(buffer.toString("utf8")); return; }
      const input = hello ? decodeInput(buffer) : undefined;
      if (!input) { bye("invalid_frame", "A binary frame only the server sends", CLOSE.hello); return; }
      subs.get(input.sub)?.sub?.input(input.bytes, input.frame);
    });
    socket.on("close", () => {
      sockets.delete(socket);
      for (const abort of calls.values()) abort.abort();
      calls.clear();
      const open = [...subs.values()];
      subs.clear();
      for (const entry of open) entry.sub?.close();
    });
  }

  await new Promise<void>((resolve, reject) => { http.once("error", reject); http.listen(0, "127.0.0.1", () => resolve()); });
  const { port } = http.address() as AddressInfo;
  if (RESERVED_PORTS.includes(port)) { await new Promise(resolve => http.close(resolve)); throw new Error(`refusing the daemon's reserved port ${port}`); }
  let closing: Promise<void> | undefined;
  return {
    url: `ws://127.0.0.1:${port}/ws`, ticket, ...(served.showcase ? { showcase: served.showcase } : {}),
    close() {
      closing ??= new Promise<void>(resolve => {
        for (const socket of sockets) {
          if (socket.readyState !== WebSocket.OPEN) continue;
          socket.send(JSON.stringify({ t: "bye", reason: "shutdown", message: "The mock server is stopping", supported: [PROTOCOL_GENERATION] }));
          socket.close(CLOSE.shutdown, "The mock server is stopping");
        }
        for (const context of contexts.values()) context.requests.close();
        fault.close();
        served.scheduler.stop();
        wss.close(() => http.close(() => resolve()));
        http.closeAllConnections();
      });
      return closing;
    },
  };
}

export function parseArguments(argv: readonly string[]): ServeArguments {
  const args = argv[0] === "--" ? argv.slice(1) : [...argv];
  const values = new Map<string, string>();
  for (let index = 0; index < args.length; index += 2) {
    const flag = args[index], value = args[index + 1];
    if (!["--scenario", "--minibot", "--machine", "--workspace", "--fixture", "--seed", "--lifetime", "--clock", "--device-upgrade"].includes(flag)) throw new MockServerUsageError(`unknown argument ${flag}; usage: serve (--scenario <demo|empty|stress|agents> [--workspace <name>] [--fixture due-reminder|visuals|showcase [--seed <n>] | --clock manual] | --minibot <state id> [--machine <atlas|boreal|this-mac>]) [--device-upgrade <token>] [--lifetime stdin]`);
    if (value === undefined) throw new MockServerUsageError(`${flag} needs a value`);
    values.set(flag, value);
  }
  const scenario = values.get("--scenario"), minibot = values.get("--minibot"), machine = values.get("--machine"), lifetime = values.get("--lifetime");
  const clock = values.get("--clock");
  if (clock !== undefined && clock !== "manual") throw new MockServerUsageError(`--clock supports manual, not ${clock}`);
  if (lifetime !== undefined && lifetime !== "stdin") throw new MockServerUsageError(`--lifetime supports only stdin, which stops the server when its stdin closes; got ${lifetime}`);
  const deviceUpgrade = values.get("--device-upgrade");
  if (deviceUpgrade === "") throw new MockServerUsageError("--device-upgrade needs a non-empty synthetic token");
  const common = { ...(lifetime === undefined ? {} : { lifetime: "stdin" as const }), ...(deviceUpgrade === undefined ? {} : { deviceUpgrade }) };
  if ((scenario === undefined) === (minibot === undefined)) throw new MockServerUsageError("pass exactly one of --scenario <name> or --minibot <state id>");
  if (scenario !== undefined) {
    if (machine !== undefined) throw new MockServerUsageError("--machine applies only to --minibot");
    const workspace = values.get("--workspace"), fixture = values.get("--fixture"), seed = values.get("--seed");
    if (fixture !== undefined && (!(fixture === "due-reminder" || fixture === "visuals" || fixture === "showcase") || scenario !== "demo")) throw new MockServerUsageError("--fixture supports only due-reminder, visuals or showcase with --scenario demo");
    if (fixture === "showcase" && workspace !== undefined) throw new MockServerUsageError("--fixture showcase opens its own workspace; drop --workspace");
    if (seed !== undefined && fixture !== "showcase") throw new MockServerUsageError("--seed applies only to --fixture showcase");
    if (seed !== undefined && !/^\d{1,9}$/.test(seed)) throw new MockServerUsageError(`--seed takes a whole number of at most 9 digits; got ${seed}`);
    if (clock !== undefined && fixture === "due-reminder") throw new MockServerUsageError("--clock manual requires --scenario without --fixture; due-reminder owns its clock");
    try { return { scenario: parseScenario(scenario), ...(workspace === undefined ? {} : { workspace }), ...(fixture === undefined ? {} : { fixture: fixture as "due-reminder" | "visuals" | "showcase" }), ...(seed === undefined ? {} : { seed: Number(seed) }), ...(clock === undefined ? {} : { clock: "manual" as const }), ...common }; } catch (error) { throw new MockServerUsageError((error as Error).message); }
  }
  if (values.has("--seed")) throw new MockServerUsageError("--seed applies only to --fixture showcase");
  if (values.has("--workspace")) throw new MockServerUsageError("--workspace applies only to --scenario");
  if (clock !== undefined) throw new MockServerUsageError("--clock manual applies only to --scenario");
  const fixture = values.get("--fixture");
  if (fixture !== undefined && fixture !== "onboarded") throw new MockServerUsageError("--minibot supports only --fixture onboarded");
  return { minibot: minibot!, ...(machine === undefined ? {} : { machine: machine as MockWorldMachineId }), ...(fixture === undefined ? {} : { fixture: "onboarded" as const }), ...common };
}

async function main() {
  let server: MockServer;
  let lifetime: ServeArguments["lifetime"];
  try {
    const { lifetime: requested, ...options } = parseArguments(process.argv.slice(2));
    lifetime = requested;
    server = await startMockServer(options);
  }
  catch (error) {
    if (!(error instanceof MockServerUsageError) && !(error instanceof UnknownMockWorldState)) throw error;
    process.stderr.write(`${error.message}\n`);
    process.exitCode = 2;
    return;
  }
  let stopping = false;
  const stop = () => {
    if (stopping) return;
    stopping = true;
    if (lifetime === "stdin") process.stdin.destroy();
    void server.close();
  };
  process.once("SIGTERM", stop);
  process.once("SIGINT", stop);
  if (lifetime === "stdin") {
    process.stdin.once("close", stop);
    process.stdin.resume();
  }
  if (server.showcase) process.stdout.write(`mock-server showcase=${JSON.stringify(server.showcase)}\n`);
  process.stdout.write(`mock-server url=${server.url} ticket=${server.ticket}\n`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) void main();
