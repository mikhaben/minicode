import { METHOD_ATTRS, olderSide, PROTOCOL_GENERATION } from "@minicode/protocol";
import type { BuildStamp, ClientKind, DeviceIdentity, LanRoute, MethodName, ServerFrame, Welcome } from "@minicode/protocol";
import { HostError, limitError, RequestFailure, serverError } from "../errors";
import { PROTOCOL_MISMATCH_TEXT, VALUE_UNCHANGED, type CallOptions, type HostDataSource, type HostStatus, type MethodParams, type MethodResult, type OutboxEntry, type ReadOptions, type ReadResult, type SubscribePriority } from "../types";
import { createReassembler, decodeDeflateText, FrameFailure, parseFrame, stableJSON } from "./frames";
import { isLoopbackUrl } from "../pairing/link";
import { decodeBinary } from "./binary";
import { createSubscriptions } from "./subscriptions";
import { createClientRequests } from "./clientRequests";
import { lanRoute } from "./lan";

export interface SocketLike {
  binaryType: "arraybuffer";
  readonly readyState: number;
  send(data: string | ArrayBuffer): void;
  close(code?: number, reason?: string): void;
  onopen: (() => void) | null;
  onmessage: ((event: { data: string | ArrayBuffer }) => void) | null;
  onclose: ((event: { code: number; reason: string }) => void) | null;
  onerror: (() => void) | null;
}
export type SocketFactory = (url: string, protocols: string[], headers?: Record<string, string>) => SocketLike;
export type ConnectInfo = { url: string; ticket: string };
export type DirectDial = { url: string; token: string };
export type OpenedSocket = { url: string; socket: SocketLike };
export interface LanOptions {
  open(): OpenedSocket | undefined;
  learned(route: LanRoute | undefined): void;
  headStartMs: number;
  deadlineMs: number;
}
const DEVICE_UPGRADE_CAPABILITY = "device-upgrade-v1";
const LAN_ENABLED_CAPABILITY = "lan-enabled-v1";
/** What to update, from the generations a refusing daemon speaks; a close without its `bye` names none, so which side is older is unknown. */
function protocolMismatch(supported: readonly number[]): string {
  const older = olderSide(supported);
  return PROTOCOL_MISMATCH_TEXT[older === "this" ? "app" : older === "other" ? "backend" : "both"];
}

/** `app_outdated`: the running local backend speaks a newer protocol than this app, which must update; it is never downgraded. */
export type ConnectRefusal = { reason: "stopped" | "not_installed" | "start_failed" | "unpaired" | "app_outdated"; message: string };
export interface ConnectorOptions {
  openSocket: SocketFactory;
  /** `signal` aborts when the dial is abandoned, so its ticket request ends with it. */
  connectInfo(signal: AbortSignal): Promise<ConnectInfo | ConnectRefusal>;
  direct?: () => DirectDial;
  lan?: LanOptions;
  /** `app` is the app the connection acts for, which every desktop, web and mobile hello states (backend D323). */
  /** `version` and `stamp` are this app's release, which a machine records on its device (backend D383). */
  client: { id: string; name: string; kind: ClientKind; app: string; version?: string | null; stamp?: BuildStamp | null };
  /** A paired device's own name and icon, read at each hello; the machine keeps the newer copy (D252). */
  device?: () => DeviceIdentity | undefined;
  features: string[];
  compress?: boolean;
  expectEnvironmentId?: string;
  /** Whether the device has a network when the connector starts; without one it waits for `setOnline(true)` to dial. */
  online?: boolean;
  onProbeChange?(pending: boolean): void;
  probeAfterMs?: number;
  probeDeadlineMs?: number;
  openDeadlineMs?: number;
  welcomeDeadlineMs?: number;
  hedgeAfterMs?: number;
  maxDelayMs?: number;
  deliveryBudgetMs?: number;
  random?: () => number;
  scheduler?: { setTimeout(fn: () => void, ms: number): unknown; clearTimeout(handle: unknown): void; now?(): number };
}
/** An uncertain command with what it was sent with, so another connector of the same machine can retry it (root E29). */
export type UncertainCommand = { entry: OutboxEntry; method: MethodName; params: MethodParams<MethodName>; signature: string };
export interface Connector extends HostDataSource {
  reconnect(): void; setOnline(online: boolean): void; close(): void;
  wake(options?: { probeMs?: number; replaceAfterMs?: number }): void;
  /**
   * The app is being suspended, its timers frozen with it: no deadline armed before decides the
   * connection's health once they run late, and nothing is dialed until `wake` or `reconnect`.
   * A dial in flight is abandoned and waits to be redialed.
   */
  suspend(): void;
  /** When the last frame arrived from the daemon, undefined before the first. */
  lastHeard(): number | undefined;
  /** The uncertain commands, for a pairing that ends before they were retried or discarded. */
  uncertainCommands(): UncertainCommand[];
  /** Holds commands an earlier connection to this machine left uncertain; they stay uncertain until retried or discarded. */
  adoptUncertain(commands: readonly UncertainCommand[]): void;
  /** Drops an uncertain command the user gave up on; nothing is sent. */
  discard(commandId: string, env?: string): void;
}

type Pending = {
  id: number; method: MethodName; params: MethodParams<MethodName>; options: CallOptions;
  commandId?: string; key?: string; signature: string; sent: boolean; read?: { have?: string };
  promise: Promise<unknown>; resolve(value: unknown): void; reject(error: HostError): void; cleanup(): void; abort(): void;
};
type Dial = { socket?: SocketLike; openTimer?: unknown; started: number; opened?: number; fail(message: string, reason: string): void; abort: AbortController; direct: boolean; takeOver?: () => void; welcomeBy?: number };
type LanAttempt = { socket: SocketLike; timer?: unknown; started: number; opened?: number; unwelcomed: boolean; savedFailure: [message: string, reason: string] };
type Replacement = { id: number; socket?: SocketLike; openTimer?: unknown; welcomeTimer?: unknown; abort: AbortController; direct: boolean; unwelcomed: boolean; takeOver?: () => void };
const DELIVERY_BUDGET_MS = 8;
/**
 * A dial at least this old when the device's path may have changed started on the old path; a
 * younger one probably started on the new path, and its hedge still covers it. Orca's
 * STALE_DIAL_AGE_MS (mobile/src/transport/rpc-stale-dial.ts), which also coalesces a burst of
 * network and foreground nudges into one redial.
 */
const STALE_DIAL_MS = 2_000;

export function createConnector(options: ConnectorOptions): Connector {
  const scheduler: NonNullable<ConnectorOptions["scheduler"]> = options.scheduler ?? { setTimeout: (fn, ms) => setTimeout(fn, ms), clearTimeout: handle => clearTimeout(handle as number) };
  const now = () => scheduler.now?.() ?? Date.now();
  // Fast reconnect D3: match the daemon's 10 s ping rhythm; allow WireGuard's 5 s rekey plus a round trip.
  const probeAfterMs = options.probeAfterMs ?? 10_000;
  const probeDeadlineMs = options.probeDeadlineMs ?? 6_000;
  // CH3: socket open gets 12 s; hello-to-welcome gets 10 s.
  const openDeadlineMs = options.openDeadlineMs ?? 12_000;
  const welcomeDeadlineMs = options.welcomeDeadlineMs ?? 10_000;
  // Fast reconnect D1: observed ticket-to-open 0.054–0.593 s; a DERP dial takes about 0.3–2.3 s.
  const hedgeAfterMs = options.hedgeAfterMs ?? 3_000;
  // CH5: local ceiling 5 s; remote callers choose their own ceiling.
  const maxDelayMs = options.maxDelayMs ?? 5_000;
  const deliveryBudgetMs = options.deliveryBudgetMs ?? (options.client.kind === "mobile" ? DELIVERY_BUDGET_MS : undefined);
  // A deadline that runs more than this many times its length after it was armed ran late because
  // the process was paused, not because the link is dead: orca's WAKE_GAP_MS, a tick gap of three
  // intervals (src/main/ssh/ssh-channel-multiplexer.ts:62-64, its issue #7773).
  const pausedFactor = 3;
  const random = options.random ?? Math.random;
  let status: HostStatus = { kind: "connecting" };
  let welcome: Welcome | undefined;
  let socket: SocketLike | undefined;
  let generation = 0;
  let nextId = 0;
  let closed = false;
  let online = options.online ?? true;
  let episodeStart = now();
  let episodeAttempts = 0;
  let restartEpisodeOnResume = !online;
  /** A dropped or not yet started connection that dials on the next `wake`, after its backoff, or once online. */
  let waiting = !online;
  let suspended = false;
  let lastReceived: number | undefined;
  /** Whether the current socket sent its hello and has no welcome yet. */
  let unwelcomed = false;
  let nextDialDirect = options.direct !== undefined;
  let socketOpenedDirect = false;
  /** Hellos sent on sockets abandoned before their welcome, each of which may still reach the daemon. */
  let abandonedHellos = 0;
  const dials = new Set<Dial>();
  let lan: LanAttempt | undefined;
  let preferSaved = false;
  let savedDialTimer: unknown;
  let hedgeTimer: unknown;
  let welcomeTimer: unknown;
  let welcomeDue = 0;
  let silenceTimer: unknown;
  let probeTimer: unknown;
  let replacementTimer: unknown;
  let replacement: Replacement | undefined;
  let replacementSeq = 0;
  let commandsAwaitingProbe = false;
  /** When the probe in flight drops the connection; a quicker probe moves it earlier, never later. */
  let probeDue = 0;
  let attempt = 0;
  let delay = 250; // CH5: initial backoff ceiling.
  let reconnectTimer: unknown;
  let stableTimer: unknown;
  const statuses = new Set<(value: HostStatus) => void>();
  const outboxListeners = new Set<(value: readonly OutboxEntry[]) => void>();
  const pending = new Map<number, Pending>();
  const receipts = new Map<string, { signature: string; promise: Promise<unknown> }>();
  const uncertain = new Map<string, UncertainCommand>();
  const reassembler = createReassembler();
  const deliveryBuckets: [Map<object, () => void>, Map<object, () => void>, Map<object, () => void>, Map<object, () => void>] = [
    new Map(), new Map(), new Map(), new Map(),
  ];
  const deliveryPriority = new Map<object, SubscribePriority>();
  let deliveryCount = 0;
  let deliveryTimer: unknown;
  let draining = false;
  function scheduleDelivery(fn: () => void, priority: SubscribePriority = 2): object {
    const handle = {};
    deliveryBuckets[priority].set(handle, fn);
    deliveryPriority.set(handle, priority);
    deliveryCount++;
    scheduleDrain();
    return handle;
  }
  function nextDelivery(): [object, () => void] | undefined {
    for (const bucket of deliveryBuckets) {
      const first = bucket.entries().next();
      if (!first.done) return first.value;
    }
    return undefined;
  }
  function scheduleDrain() {
    if (draining || deliveryTimer !== undefined || !deliveryCount) return;
    deliveryTimer = scheduler.setTimeout(() => {
      deliveryTimer = undefined; draining = true;
      const started = now();
      let ran = 0;
      try {
        while (deliveryCount) {
          if (ran > 0 && deliveryBudgetMs !== undefined && now() - started >= deliveryBudgetMs) break;
          const entry = nextDelivery();
          if (!entry) break;
          const [handle, fn] = entry;
          const priority = deliveryPriority.get(handle)!;
          deliveryBuckets[priority].delete(handle);
          deliveryPriority.delete(handle);
          deliveryCount--;
          ran++;
          fn();
        }
      } finally { draining = false; scheduleDrain(); }
    }, 0);
  }
  function cancelDelivery(handle: unknown) {
    const key = handle as object;
    const priority = deliveryPriority.get(key);
    if (priority === undefined) return;
    deliveryPriority.delete(key);
    if (deliveryBuckets[priority].delete(key)) deliveryCount--;
    if (!deliveryCount && deliveryTimer !== undefined) {
      scheduler.clearTimeout(deliveryTimer); deliveryTimer = undefined;
    }
  }
  function allocateId() {
    if (nextId >= Number.MAX_SAFE_INTEGER) throw limitError("socket_ids", Number.MAX_SAFE_INTEGER, nextId + 1);
    return ++nextId;
  }
  function send(data: string | ArrayBuffer) {
    if (status.kind !== "open" || !socket) return false;
    try { socket.send(data); return true; } catch { dropped("Socket write failed"); return false; }
  }
  const subscriptions = createSubscriptions({
    allocateId, welcome: () => status.kind === "open" ? welcome : undefined, send,
    discard: id => reassembler.discard(id),
    schedule: scheduleDelivery, cancel: cancelDelivery,
  });
  const clientRequests = createClientRequests({
    call, generation: () => generation, isOpen: () => status.kind === "open",
    origin: () => ({ environmentId: welcome!.environmentId, name: welcome!.environmentId }),
    schedule: scheduleDelivery, cancel: cancelDelivery,
  });
  subscriptions.subscribe("client.requests", {}, { snapshot: clientRequests.update, event: clientRequests.update });
  const commandKey = (env: string | undefined, commandId: string) => stableJSON([env ?? welcome?.environmentId, commandId]);
  function attachAbort(request: Pending, signal?: AbortSignal) {
    if (!signal) return;
    const cleanup = request.cleanup;
    signal.addEventListener("abort", request.abort, { once: true });
    request.cleanup = () => { cleanup(); signal.removeEventListener("abort", request.abort); };
  }
  function setStatus(value: HostStatus) { status = value; for (const listener of statuses) listener(value); }
  function outboxChanged() { for (const listener of outboxListeners) listener([...uncertain.values()].map(value => value.entry)); }
  function settle(request: Pending, error?: HostError, result?: unknown, answered = false) {
    pending.delete(request.id);
    reassembler.discard(request.id);
    request.cleanup();
    if (request.key) receipts.delete(request.key);
    if (error) {
      if (request.key) {
        if (error.uncertain) {
          uncertain.set(request.key, {
            entry: { commandId: request.commandId!, method: request.method as OutboxEntry["method"], env: request.options.env, state: "uncertain", error: error.wire },
            method: request.method, params: request.params, signature: request.signature,
          });
          outboxChanged();
        } else if (answered && uncertain.delete(request.key)) outboxChanged();
      }
      request.reject(error);
    } else {
      if (request.key && uncertain.delete(request.key)) outboxChanged();
      request.resolve(result);
    }
  }
  function cancelReplacement(preserveAbandoned = true) {
    scheduler.clearTimeout(replacementTimer);
    replacementTimer = undefined;
    if (!replacement) return;
    const current = replacement;
    replacement = undefined;
    scheduler.clearTimeout(current.openTimer);
    scheduler.clearTimeout(current.welcomeTimer);
    if (preserveAbandoned && current.unwelcomed) abandonedHellos++;
    current.abort.abort();
    current.socket?.close(1000);
  }
  function cancelLan() {
    if (!lan) return;
    const current = lan;
    lan = undefined;
    scheduler.clearTimeout(current.timer);
    if (current.unwelcomed) abandonedHellos++;
    current.socket.close(1000);
  }
  function retire(message: string) {
    generation++;
    scheduler.clearTimeout(stableTimer);
    for (const timer of [hedgeTimer, savedDialTimer, welcomeTimer, silenceTimer, probeTimer]) scheduler.clearTimeout(timer);
    hedgeTimer = savedDialTimer = welcomeTimer = silenceTimer = probeTimer = undefined;
    cancelReplacement(true);
    cancelLan();
    if (unwelcomed) abandonedHellos++;
    unwelcomed = false;
    const activeSocket = socket;
    socket = undefined;
    let closedActive = false;
    for (const dial of dials) {
      if (dial.socket === activeSocket) closedActive = true;
      abandon(dial);
    }
    if (activeSocket && !closedActive) {
      activeSocket.onopen = activeSocket.onmessage = activeSocket.onclose = activeSocket.onerror = null;
      activeSocket.close(1000);
    }
    reassembler.clear();
    subscriptions.dropped();
    clientRequests.dropped();
    for (const request of [...pending.values()]) if (request.sent) settle(request, new HostError(message, { kind: "disconnected", uncertain: request.commandId !== undefined }));
  }
  function abandon(dial: Dial) {
    dials.delete(dial);
    scheduler.clearTimeout(dial.openTimer);
    dial.abort.abort();
    dial.socket?.close(1000);
  }
  function fail(reason: string, message: string) {
    scheduler.clearTimeout(reconnectTimer);
    waiting = false;
    retire(message);
    setStatus({ kind: "failed", reason, message });
    for (const request of [...pending.values()]) settle(request, new HostError(message, { kind: "disconnected" }));
  }
  function dropped(message: string, reason = "disconnected") {
    if (closed) return;
    if (status.kind === "open") startEpisode();
    const retryDelay = delay / 2 + random() * delay / 2;
    const retrying = online && !suspended;
    preferSaved ||= !!lan?.unwelcomed;
    retire(message);
    attempt++;
    waiting = true;
    setStatus({ kind: "reconnecting", attempt, lastError: { reason, message }, nextRetryAt: retrying ? now() + retryDelay : null });
    if (retrying) reconnectTimer = scheduler.setTimeout(() => { void dial(); }, retryDelay);
    delay = Math.min(delay * 2, maxDelayMs);
  }
  /**
   * Calls `expire` `ms` from now, through `store`'s handle. One that runs after a pause gives the
   * frames queued behind it a full `ms` more, so a healthy connection is not judged on waking.
   */
  function deadline(ms: number, expire: () => void, store: (handle: unknown) => void) {
    const armed = now();
    store(scheduler.setTimeout(() => {
      if (now() - armed > pausedFactor * ms) deadline(ms, expire, store);
      else expire();
    }, ms));
  }
  /**
   * The daemon gave this connection's client id to a newer hello. Every connector's id is its own (a
   * launch or window nonce), so a hello this connector abandoned unwelcomed may have landed late, as
   * around a suspend, and one redial per such hello takes the id back (D114). Otherwise another
   * client holds the id, and redialing would evict it in turn, so the takeover is final (CH5).
   */
  function replaced(message: string) {
    if (replacement?.unwelcomed || lan?.unwelcomed) {
      const old = socket;
      socket = undefined;
      if (old) {
        old.onopen = old.onmessage = old.onclose = old.onerror = null;
        old.close(1000);
      }
      return;
    }
    if (abandonedHellos === 0) { fail("replaced", message); return; }
    abandonedHellos--;
    dropped(message, "replaced");
  }
  function requireWelcomeWithin(ms: number, dial: Dial) {
    if (welcomeTimer !== undefined && welcomeDue <= now() + ms) return;
    scheduler.clearTimeout(welcomeTimer);
    deadline(ms, () => dial.fail(`No welcome within ${ms} ms`, "welcome_timeout"), handle => { welcomeTimer = handle; welcomeDue = now() + ms; });
  }
  function armSilence() {
    scheduler.clearTimeout(silenceTimer);
    if (status.kind === "open" && !suspended) silenceTimer = scheduler.setTimeout(() => probe(probeDeadlineMs), probeAfterMs);
  }
  function armStable() {
    // C8: monocode's STABLE_CONNECTION_PERIOD resets backoff after 60 s.
    stableTimer = scheduler.setTimeout(() => { delay = 250; attempt = 0; preferSaved = false; }, 60_000);
  }
  function inbound() {
    const probed = probeTimer !== undefined;
    scheduler.clearTimeout(probeTimer); probeTimer = undefined;
    cancelReplacement(true);
    cancelLan();
    if (probed) options.onProbeChange?.(false);
    armSilence();
  }
  function probe(deadlineMs: number) {
    if (status.kind !== "open" || suspended) return;
    const inFlight = probeTimer !== undefined;
    if (inFlight && probeDue <= now() + deadlineMs) return;
    scheduler.clearTimeout(probeTimer);
    scheduler.clearTimeout(silenceTimer); silenceTimer = undefined;
    deadline(deadlineMs, () => dropped(`No inbound frame within ${deadlineMs} ms of probe`, "unresponsive"), handle => { probeTimer = handle; probeDue = now() + deadlineMs; });
    // Any inbound frame answers a probe, so one already sent answers a quicker one too.
    if (!inFlight) {
      options.onProbeChange?.(true);
      send(JSON.stringify({ t: "req", id: allocateId(), method: "backend.ping", params: {} }));
    }
  }
  function wake(wakeOptions: { probeMs?: number; replaceAfterMs?: number } = {}) {
    suspended = false;
    resume(wakeOptions);
  }
  function resume(wakeOptions: { probeMs?: number; replaceAfterMs?: number } = {}) {
    if (closed || suspended || status.kind === "failed") return;
    if (!online) {
      if (status.kind === "open") probe(wakeOptions.probeMs ?? probeDeadlineMs);
      return;
    }
    if (waiting && restartEpisodeOnResume) startEpisode();
    restartEpisodeOnResume = false;
    if (status.kind === "open") {
      if (wakeOptions.probeMs !== undefined) probe(wakeOptions.probeMs);
      else if (wakeOptions.replaceAfterMs !== undefined) probe(probeDeadlineMs);
      else if (now() - (lastReceived ?? 0) >= probeAfterMs) probe(probeDeadlineMs);
      else if (silenceTimer === undefined && probeTimer === undefined) armSilence();
      if (wakeOptions.replaceAfterMs !== undefined && probeTimer !== undefined && !replacement && !lan && replacementTimer === undefined) {
        const after = Math.max(0, wakeOptions.replaceAfterMs);
        replacementTimer = scheduler.setTimeout(() => {
          replacementTimer = undefined;
          if (!closed && !suspended && online && status.kind === "open" && probeTimer !== undefined && !replacement) {
            replace();
          }
        }, after);
      }
      return;
    }
    const attempts = lan ? [...dials, lan] : [...dials];
    if (!waiting && wakeOptions.probeMs !== undefined && attempts.length) {
      if (attempts.every(each => now() - (each.opened ?? each.started) >= STALE_DIAL_MS)) {
        retire("The network changed");
        waiting = true;
      } else {
        for (const each of dials) {
          if (each.opened === undefined) continue;
          if (each.socket === socket) requireWelcomeWithin(wakeOptions.probeMs, each);
          else each.welcomeBy = Math.min(each.welcomeBy ?? Infinity, now() + wakeOptions.probeMs);
        }
      }
    }
    if (waiting) { scheduler.clearTimeout(reconnectTimer); delay = 250; void dial(); }
  }
  function sendRequest(request: Pending) {
    if (request.sent || status.kind !== "open" || !socket) return;
    if (request.commandId && (suspended || probeTimer !== undefined)) {
      commandsAwaitingProbe = true;
      return;
    }
    if (!welcome!.methods.includes(request.method)) { settle(request, serverError("not_found", `Unknown method ${request.method}`, "unknown_method")); return; }
    if (request.commandId && !request.key) {
      request.key = commandKey(request.options.env, request.commandId);
      const stored = receipts.get(request.key);
      if (stored && stored.promise !== request.promise) {
        pending.delete(request.id); request.cleanup();
        if (stored.signature !== request.signature) request.reject(serverError("conflict", "Command ID has different params", "command_signature_mismatch"));
        else void stored.promise.then(request.resolve, request.reject);
        return;
      }
      receipts.set(request.key, { signature: request.signature, promise: request.promise });
    }
    request.sent = true;
    const have = request.read?.have !== undefined && welcome!.capabilities.includes(VALUE_UNCHANGED) ? { have: request.read.have } : {};
    try { socket.send(JSON.stringify({ t: "req", id: request.id, method: request.method, params: request.params, commandId: request.commandId, env: request.options.env, ...have })); }
    catch { dropped("Socket write failed"); }
  }
  function receive(frame: ServerFrame) {
    if (frame.t === "part") {
      if (frame.id != null && !pending.has(frame.id) && !subscriptions.has(frame.id)) return;
      const joined = reassembler.accept(frame);
      if (joined) receive(joined);
    } else if (frame.t === "welcome") {
      if (frame.protocol !== PROTOCOL_GENERATION) { fail("protocol_mismatch", protocolMismatch([frame.protocol])); return; }
      if (status.kind === "open") { fail("invalid_frame", "Duplicate welcome"); return; }
      if (options.expectEnvironmentId !== undefined && frame.environmentId !== options.expectEnvironmentId) {
        fail("environment_mismatch", `expected ${options.expectEnvironmentId}, host says ${frame.environmentId}`); return;
      }
      welcome = frame;
      unwelcomed = false;
      acceptedSaved(frame);
      scheduler.clearTimeout(welcomeTimer);
      welcomeTimer = undefined;
      setStatus({ kind: "open", welcome });
      armSilence();
      armStable();
      subscriptions.opened();
      for (const request of [...pending.values()]) sendRequest(request);
    } else if (frame.t === "res") {
      reassembler.discard(frame.id);
      const request = pending.get(frame.id);
      if (request) settle(request, "err" in frame ? new HostError(frame.err.message, { wire: frame.err }) : undefined, "ok" in frame ? request.read ? readAnswer(request.read, frame) : frame.ok : undefined, true);
    } else if (frame.t === "snap" || frame.t === "evt" || frame.t === "end") {
      if (frame.t === "end") reassembler.discard(frame.id);
      subscriptions.frame(frame);
    } else if (frame.t === "bye") {
      if (frame.reason === "revoked") fail("unpaired", "This device was unpaired");
      else if (frame.reason === "protocol_mismatch") fail(frame.reason, protocolMismatch(frame.supported));
      else if (["hello_required", "duplicate_hello", "invalid_frame"].includes(frame.reason)) fail(frame.reason, frame.message);
      else if (frame.reason === "replaced") replaced(frame.message);
      // `hello_timeout`, `unresponsive`, `shutdown`, `duplicate_client`, `limit_exceeded` (one oversized
      // message, not a broken connection) and reasons from a newer daemon.
      else dropped(frame.message, frame.reason);
    }
  }
  function startEpisode() {
    episodeStart = now();
    episodeAttempts = 0;
    if (status.kind === "reconnecting" && status.lastError.reason !== "disconnected") setStatus({ ...status, lastError: { ...status.lastError, reason: "disconnected" } });
  }
  function handleOpenMessage(opened: SocketLike, isActive: () => boolean, event: { data: string | ArrayBuffer }) {
    if (!isActive() || socket !== opened) return;
    lastReceived = now();
    const priorProbe = probeTimer;
    try {
      if (typeof event.data === "string") {
        receive(parseFrame(event.data));
      }
      else if (event.data.byteLength && new DataView(event.data).getUint8(0) === 3) receive(parseFrame(decodeDeflateText(event.data)));
      else subscriptions.binary(decodeBinary(event.data));
      if (!isActive() || socket !== opened) return;
      if (probeTimer === priorProbe) inbound();
      if (commandsAwaitingProbe && !suspended && status.kind === "open" && probeTimer === undefined) {
        commandsAwaitingProbe = false;
        for (const request of pending.values()) sendRequest(request);
      }
    }
    catch (error) {
      if (error instanceof FrameFailure && error.id !== undefined) {
        const request = pending.get(error.id);
        if (request) settle(request, new HostError(error.message, { kind: error.error.kind,
          wire: error.error.wire ? { ...error.error.wire, uncertain: request.commandId !== undefined } : undefined, uncertain: request.commandId !== undefined }));
        else subscriptions.failure(error.id, error.error.wire?.code === "limit_exceeded");
      } else fail(error instanceof HostError && error.wire?.code === "limit_exceeded" ? "limit_exceeded" : "invalid_frame", error instanceof Error ? error.message : String(error));
    }
  }
  function adoptReplacement(rep: Replacement, frame: Welcome) {
    if (closed || status.kind !== "open" || replacement !== rep || !rep.socket) return;
    if (frame.protocol !== PROTOCOL_GENERATION) { fail("protocol_mismatch", protocolMismatch([frame.protocol])); return; }
    if (options.expectEnvironmentId !== undefined && frame.environmentId !== options.expectEnvironmentId) {
      fail("environment_mismatch", `expected ${options.expectEnvironmentId}, host says ${frame.environmentId}`); return;
    }
    const repSocket = rep.socket;
    replacement = undefined;
    scheduler.clearTimeout(replacementTimer); replacementTimer = undefined;
    scheduler.clearTimeout(rep.openTimer);
    scheduler.clearTimeout(rep.welcomeTimer);
    socketOpenedDirect = rep.direct;
    acceptedSaved(frame);
    delay = 250;
    attempt = 0;
    adopt(repSocket, frame);
  }
  function acceptedSaved(frame: Welcome) {
    nextDialDirect = options.direct !== undefined && (socketOpenedDirect || frame.capabilities.includes(DEVICE_UPGRADE_CAPABILITY));
    const route = lanRoute(frame.lan);
    if (route || !frame.capabilities.includes(LAN_ENABLED_CAPABILITY)) options.lan?.learned(route);
  }
  function adopt(next: SocketLike, frame: Welcome) {
    const probed = probeTimer !== undefined;
    const oldSocket = socket;
    if (oldSocket) {
      oldSocket.onopen = oldSocket.onmessage = oldSocket.onclose = oldSocket.onerror = null;
    }
    retire("Replaced by faster connection");
    if (oldSocket && oldSocket.readyState !== 3) oldSocket.close(1000);
    if (probed) options.onProbeChange?.(false);
    const current = generation;
    socket = next;
    welcome = frame;
    unwelcomed = false;
    lastReceived = now();
    const isActive = () => current === generation && socket === next && !closed;
    next.onopen = null;
    next.onmessage = event => handleOpenMessage(next, isActive, event);
    next.onclose = event => {
      if (!isActive()) return;
      if (event.code === 4401) fail("unpaired", "This device was unpaired");
      else if (event.code === 4410) replaced(event.reason || "Another connection took over");
      else if (event.code === 4426) fail("protocol_mismatch", protocolMismatch([]));
      else if (event.code === 4400) fail("invalid_frame", event.reason || "The machine refused this connection");
      else dropped(event.reason || "Connection closed");
    };
    next.onerror = () => { if (isActive()) dropped("Socket error"); };
    setStatus({ kind: "open", welcome });
    armSilence();
    armStable();
    subscriptions.opened();
    commandsAwaitingProbe = false;
    for (const request of [...pending.values()]) sendRequest(request);
  }
  function readUntilWelcome(opened: SocketLike, isCurrent: () => boolean, accepted: (frame: Welcome) => void, refused: (frame: Extract<ServerFrame, { t: "bye" }>) => void, failed: (message: string, reason: string) => void) {
    const parts = createReassembler();
    const accept = (frame: ServerFrame) => {
      if (!isCurrent()) return;
      if (frame.t === "part") {
        const joined = parts.accept(frame);
        if (joined) accept(joined);
      } else if (frame.t === "welcome") accepted(frame);
      else if (frame.t === "bye") refused(frame);
    };
    opened.onmessage = event => {
      if (!isCurrent()) return;
      try {
        if (typeof event.data === "string") accept(parseFrame(event.data));
        else if (event.data.byteLength && new DataView(event.data).getUint8(0) === 3) accept(parseFrame(decodeDeflateText(event.data)));
      } catch (error) {
        failed(error instanceof Error ? error.message : String(error), "invalid_frame");
      }
    };
  }
  function openDirect({ url, token }: DirectDial): OpenedSocket {
    return { url, socket: options.openSocket(url, ["minicode.1"], { Authorization: `Bearer ${token}` }) };
  }
  function openTicketed({ url, ticket }: ConnectInfo): OpenedSocket {
    return { url, socket: options.openSocket(url, ["minicode.1", `ticket.${ticket}`]) };
  }
  function sendHello(opened: SocketLike, url: string, attempt: number, since: number): boolean {
    const features = options.features.filter(feature => feature !== "deflate-v1");
    if (options.compress && !isLoopbackUrl(url)) features.push("deflate-v1");
    const device = options.device?.();
    const dialReport = { attempt, waitedMs: Math.max(0, Math.round(now() - since)) };
    try { opened.send(JSON.stringify({ t: "hello", protocol: PROTOCOL_GENERATION, client: device ? { ...options.client, device } : options.client, features, dial: dialReport })); return true; }
    catch { return false; }
  }
  function replace() {
    const local = !preferSaved && startLan(1, now(), () => {
      if (replacement?.takeOver) replacement.takeOver();
      else void startReplacement();
    });
    if (!local) { void startReplacement(); return; }
    replacementTimer = scheduler.setTimeout(() => { replacementTimer = undefined; void startReplacement(); }, options.lan!.headStartMs);
  }
  async function startReplacement() {
    if (closed || suspended || !online || status.kind !== "open" || probeTimer === undefined || replacement) return;
    const direct = nextDialDirect ? options.direct : undefined;
    const started = now();
    const rep: Replacement = { id: ++replacementSeq, abort: new AbortController(), direct: direct !== undefined, unwelcomed: false };
    replacement = rep;
    const isCurrent = () => replacement === rep && !closed && !suspended && status.kind === "open";
    const failRep = (message: string, reason = "disconnected") => {
      if (replacement !== rep) return;
      if (rep.direct) nextDialDirect = false;
      cancelReplacement(true);
      if (!socket && !lan && status.kind === "open") dropped(message, reason);
    };
    let target: () => OpenedSocket;
    if (direct) {
      target = () => openDirect(direct());
    } else {
      let info: ConnectInfo | ConnectRefusal;
      try { info = await options.connectInfo(rep.abort.signal); }
      catch (error) {
        failRep(error instanceof Error ? error.message : String(error), error instanceof RequestFailure ? error.reason : "unavailable");
        return;
      }
      if (!isCurrent()) return;
      if ("reason" in info) { fail(info.reason, info.message); return; }
      const ticketed = info;
      target = () => openTicketed(ticketed);
    }
    try {
      const { url, socket: opened } = target();
      rep.socket = opened;
      opened.binaryType = "arraybuffer";
      deadline(openDeadlineMs, () => failRep(`Socket did not open within ${openDeadlineMs} ms`, "open_timeout"), handle => { rep.openTimer = handle; });
      const takeOver = () => {
        cancelLan();
        deadline(welcomeDeadlineMs, () => failRep(`No welcome within ${welcomeDeadlineMs} ms`, "welcome_timeout"), handle => { rep.welcomeTimer = handle; });
        if (sendHello(opened, url, 1, started)) rep.unwelcomed = true;
        else failRep("Hello write failed");
      };
      opened.onopen = () => {
        if (!isCurrent()) return;
        scheduler.clearTimeout(rep.openTimer); rep.openTimer = undefined;
        if (lan?.unwelcomed) rep.takeOver = takeOver;
        else takeOver();
      };
      readUntilWelcome(opened, isCurrent, frame => {
        rep.unwelcomed = false;
        adoptReplacement(rep, frame);
      }, frame => {
        if (frame.reason === "revoked") fail("unpaired", "This device was unpaired");
        else if (frame.reason === "protocol_mismatch") fail(frame.reason, protocolMismatch(frame.supported));
        else if (["hello_required", "duplicate_hello", "invalid_frame"].includes(frame.reason)) fail(frame.reason, frame.message);
        else failRep(frame.message, frame.reason);
      }, failRep);
      opened.onclose = event => {
        if (!isCurrent()) return;
        if (rep.direct && !rep.unwelcomed) failRep(event.reason || "Connection closed");
        else if (event.code === 4401) fail("unpaired", "This device was unpaired");
        else if (event.code === 4426) fail("protocol_mismatch", protocolMismatch([]));
        else if (event.code === 4400) fail("invalid_frame", event.reason || "The machine refused this connection");
        else failRep(event.reason || "Connection closed");
      };
      opened.onerror = () => failRep("Socket error");
    } catch (error) { failRep(error instanceof Error ? error.message : String(error), "unavailable"); }
  }
  function dial() {
    if (!online || closed || suspended) return;
    waiting = false;
    if (status.kind === "reconnecting") setStatus({ ...status, nextRetryAt: now() });
    const current = ++generation;
    const savedFirst = preferSaved;
    preferSaved = false;
    if (!savedFirst && startDialLan(current)) savedDialTimer = scheduler.setTimeout(() => startSaved(current, false), options.lan!.headStartMs);
    else startSaved(current, savedFirst);
  }
  function startSaved(current: number, lanWaits: boolean) {
    scheduler.clearTimeout(savedDialTimer);
    savedDialTimer = undefined;
    hedgeTimer = scheduler.setTimeout(() => {
      hedgeTimer = undefined;
      if (current !== generation || socket || !online || closed || suspended) return;
      if (lanWaits) startDialLan(current);
      void startDial(current);
    }, hedgeAfterMs);
    void startDial(current);
  }
  function startDialLan(current: number): boolean {
    return startLan(episodeAttempts + (dials.size ? 0 : 1), episodeStart, savedFailure => {
      if (savedDialTimer !== undefined) startSaved(current, false);
      else if (!dials.size) dropped(...savedFailure);
      else [...dials].find(each => each.takeOver)?.takeOver?.();
    });
  }
  function startLan(round: number, since: number, fallBack: (savedFailure: LanAttempt["savedFailure"]) => void): boolean {
    let opening: OpenedSocket | undefined;
    try { opening = options.lan?.open(); } catch { return false; }
    if (!opening) return false;
    const { url, socket: opened } = opening;
    const attempt: LanAttempt = { socket: opened, started: now(), unwelcomed: false, savedFailure: ["Connection closed", "disconnected"] };
    lan = attempt;
    opened.binaryType = "arraybuffer";
    const isCurrent = () => lan === attempt;
    const failed = () => {
      if (!isCurrent()) return;
      preferSaved ||= attempt.unwelcomed;
      cancelLan();
      fallBack(attempt.savedFailure);
    };
    deadline(options.lan!.deadlineMs, failed, handle => { attempt.timer = handle; });
    opened.onopen = () => {
      if (!isCurrent()) return;
      attempt.opened = now();
      attempt.unwelcomed = sendHello(opened, url, round, since);
      if (!attempt.unwelcomed) failed();
    };
    readUntilWelcome(opened, isCurrent, frame => {
      if (frame.protocol !== PROTOCOL_GENERATION || options.expectEnvironmentId !== undefined && frame.environmentId !== options.expectEnvironmentId) { failed(); return; }
      scheduler.clearTimeout(attempt.timer);
      lan = undefined;
      preferSaved = true;
      adopt(opened, frame);
    }, failed, failed);
    opened.onclose = opened.onerror = failed;
    return true;
  }
  async function startDial(current: number) {
    episodeAttempts++;
    const direct = nextDialDirect ? options.direct : undefined;
    const dial: Dial = { started: now(), fail: (message, reason) => transient(message, reason), abort: new AbortController(), direct: direct !== undefined };
    dials.add(dial);
    const active = () => current === generation && dials.has(dial) && !closed;
    const transient = (message: string, reason = "disconnected") => {
      if (!active()) return;
      if (dial.direct && status.kind !== "open") nextDialDirect = false;
      if (socket === dial.socket && socket !== undefined) { dropped(message, reason); return; }
      abandon(dial);
      if (dials.size) return;
      if (lan) lan.savedFailure = [message, reason];
      else dropped(message, reason);
    };
    let target: () => OpenedSocket;
    if (direct) {
      target = () => openDirect(direct());
    } else {
      let info: ConnectInfo | ConnectRefusal;
      try { info = await options.connectInfo(dial.abort.signal); }
      catch (error) {
        transient(error instanceof Error ? error.message : String(error), error instanceof RequestFailure ? error.reason : "unavailable");
        return;
      }
      if (!active()) return;
      if ("reason" in info) { fail(info.reason, info.message); return; }
      const ticketed = info;
      target = () => openTicketed(ticketed);
    }
    try {
      const { url, socket: opened } = target();
      dial.socket = opened;
      opened.binaryType = "arraybuffer";
      deadline(openDeadlineMs, () => transient(`Socket did not open within ${openDeadlineMs} ms`, "open_timeout"), handle => { dial.openTimer = handle; });
      const takeOver = () => {
        if (!active() || socket) return;
        cancelLan();
        socket = opened;
        socketOpenedDirect = dial.direct;
        scheduler.clearTimeout(hedgeTimer); hedgeTimer = undefined;
        for (const other of dials) if (other !== dial) abandon(other);
        requireWelcomeWithin(Math.max(1, Math.min(welcomeDeadlineMs, (dial.welcomeBy ?? Infinity) - now())), dial);
        if (sendHello(opened, url, episodeAttempts, episodeStart)) unwelcomed = true;
        else transient("Hello write failed");
      };
      opened.onopen = () => {
        if (!active() || socket) return;
        scheduler.clearTimeout(dial.openTimer); dial.openTimer = undefined;
        dial.opened = now();
        if (lan?.unwelcomed) dial.takeOver = takeOver;
        else takeOver();
      };
      opened.onmessage = event => handleOpenMessage(opened, active, event);
      opened.onclose = event => {
        if (!active()) return;
        if (dial.direct && socket !== opened) transient(event.reason || "Connection closed");
        else if (event.code === 4401) fail("unpaired", "This device was unpaired");
        else if (event.code === 4410) replaced(event.reason || "Another connection took over");
        else if (event.code === 4426) fail("protocol_mismatch", protocolMismatch([]));
        // The close after `hello_required`, `duplicate_hello` or `invalid_frame`, whose `bye` didn't arrive.
        else if (event.code === 4400) fail("invalid_frame", event.reason || "The machine refused this connection");
        else transient(event.reason || "Connection closed");
      };
      opened.onerror = () => transient("Socket error");
    } catch (error) { transient(error instanceof Error ? error.message : String(error), "unavailable"); }
  }
  function readAnswer(read: { have?: string }, frame: { ok: unknown; digest?: string | null; unchanged?: boolean | null }): ReadResult<MethodName> {
    const digest = frame.digest ?? undefined;
    if (frame.unchanged) return { unchanged: true, digest: digest ?? read.have ?? "" };
    return { unchanged: false, value: frame.ok as MethodResult<MethodName>, ...(digest === undefined ? {} : { digest }) };
  }
  function read<M extends MethodName>(method: M, params: MethodParams<M>, readOptions: ReadOptions = {}): Promise<ReadResult<M>> {
    const { have, ...callOptions } = readOptions;
    return call(method, params, callOptions, { have }) as unknown as Promise<ReadResult<M>>;
  }
  function call<M extends MethodName>(method: M, params: MethodParams<M>, callOptions: CallOptions = {}, reading?: { have?: string }): Promise<MethodResult<M>> {
    if (callOptions.signal?.aborted) return Promise.reject(serverError("cancelled", "Request cancelled"));
    if (closed || status.kind === "failed") return Promise.reject(new HostError("Host is disconnected", { kind: "disconnected" }));
    if (!Object.prototype.hasOwnProperty.call(METHOD_ATTRS, method)) return Promise.reject(serverError("not_found", `Unknown method ${method}`, "unknown_method"));
    const attrs = METHOD_ATTRS[method];
    if (!attrs.webview) return Promise.reject(serverError("forbidden", `Socket-only method ${method}`, "socket_only"));
    const payload = structuredClone(params);
    const commandId = attrs.command ? callOptions.commandId ?? crypto.randomUUID() : undefined;
    const signature = attrs.command ? stableJSON({ method, params: payload }) : "";
    const key = commandId && (callOptions.env !== undefined || welcome) ? commandKey(callOptions.env, commandId) : undefined;
    const saved = key ? uncertain.get(key) : undefined;
    if (saved && saved.signature !== signature) return Promise.reject(serverError("conflict", "Command ID has different params", "command_signature_mismatch"));
    const stored = key ? receipts.get(key) : undefined;
    if (stored) {
      if (stored.signature !== signature) return Promise.reject(serverError("conflict", "Command ID has different params", "command_signature_mismatch"));
      const shared = [...pending.values()].find(request => request.promise === stored.promise);
      if (shared) attachAbort(shared, callOptions.signal);
      return stored.promise as Promise<MethodResult<M>>;
    }
    if (commandId && !key) {
      const waiting = [...pending.values()].find(request => request.commandId === commandId && request.options.env === callOptions.env);
      if (waiting) {
        if (waiting.signature !== signature) return Promise.reject(serverError("conflict", "Command ID has different params", "command_signature_mismatch"));
        attachAbort(waiting, callOptions.signal);
        return waiting.promise as Promise<MethodResult<M>>;
      }
    }
    let resolve!: (value: unknown) => void;
    let reject!: (error: HostError) => void;
    const promise = new Promise<unknown>((yes, no) => { resolve = yes; reject = no; });
    const request: Pending = { id: allocateId(), method, params: payload, options: { ...callOptions }, commandId, key, signature, sent: false, ...(reading ? { read: reading } : {}), promise, resolve, reject, cleanup: () => {}, abort: () => {} };
    pending.set(request.id, request);
    if (key) receipts.set(key, { signature, promise });
    const abort = () => {
      if (!pending.has(request.id)) return;
      if (request.sent) {
        try { socket?.send(JSON.stringify({ t: "cancel", id: request.id })); } catch { dropped("Cancel write failed"); }
      }
      if (pending.has(request.id)) settle(request, serverError("cancelled", "Request cancelled"));
    };
    request.abort = abort;
    attachAbort(request, callOptions.signal);
    sendRequest(request);
    return promise as Promise<MethodResult<M>>;
  }
  void dial();
  return {
    get status() { return status; },
    onStatus(listener) { statuses.add(listener); return () => { statuses.delete(listener); }; },
    call: (method, params, callOptions) => call(method, params, callOptions),
    read,
    subscribe: subscriptions.subscribe,
    onClientRequest: clientRequests.onClientRequest,
    get outbox() { return [...uncertain.values()].map(value => value.entry); },
    onOutbox(listener) { outboxListeners.add(listener); return () => { outboxListeners.delete(listener); }; },
    async retry(commandId, env) {
      const saved = uncertain.get(commandKey(env, commandId));
      if (!saved) throw serverError("not_found", `Unknown command ${commandId}`);
      await call(saved.method, saved.params, { env: saved.entry.env, commandId });
    },
    uncertainCommands: () => [...uncertain.values()].map(command => structuredClone(command)),
    adoptUncertain(commands) {
      for (const command of commands) uncertain.set(commandKey(command.entry.env, command.entry.commandId), structuredClone(command));
      if (commands.length) outboxChanged();
    },
    discard(commandId, env) {
      if (uncertain.delete(commandKey(env, commandId))) outboxChanged();
    },
    reconnect() {
      if (closed) return;
      suspended = false;
      startEpisode();
      restartEpisodeOnResume = !online;
      scheduler.clearTimeout(reconnectTimer);
      retire("Reconnecting"); delay = 250; attempt = 1; preferSaved = false;
      waiting = true;
      const lastError = status.kind === "reconnecting" ? status.lastError : status.kind === "failed" ? { reason: status.reason, message: status.message } : { reason: "disconnected", message: "Reconnecting" };
      setStatus({ kind: "reconnecting", attempt, lastError, nextRetryAt: online ? now() : null });
      void dial();
    },
    wake,
    suspend() {
      if (closed || suspended) return;
      suspended = true;
      restartEpisodeOnResume = true;
      for (const timer of [silenceTimer, probeTimer, reconnectTimer]) scheduler.clearTimeout(timer);
      silenceTimer = probeTimer = reconnectTimer = undefined;
      cancelReplacement(true);
      cancelLan();
      preferSaved = false;
      options.onProbeChange?.(false);
      if (status.kind !== "open" && status.kind !== "failed" && !waiting) { retire("Suspended"); waiting = true; }
    },
    lastHeard: () => lastReceived,
    setOnline(value) {
      online = value;
      if (!value) {
        restartEpisodeOnResume = true;
        scheduler.clearTimeout(reconnectTimer);
        cancelReplacement(true);
        cancelLan();
        // An open socket is asked whether it still works, since an offline report can be wrong; a
        // dial in flight cannot outlive the network and waits for it.
        if (status.kind === "open") probe(probeDeadlineMs);
        else if (status.kind !== "failed" && !waiting) { retire("The device went offline"); waiting = true; }
        if (status.kind === "reconnecting") setStatus({ ...status, nextRetryAt: null });
      }
      else resume();
    },
    close() {
      if (closed) return;
      closed = true;
      fail("stopped", "Connector closed");
      subscriptions.close("unsubscribed");
    },
  };
}
