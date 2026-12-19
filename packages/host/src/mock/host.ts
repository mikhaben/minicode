import { METHOD_ATTRS, TOPIC_ATTRS, PROTOCOL_GENERATION } from "@minicode/protocol";
import type { AccountProvider, AccountsSnapshot, ClientKind, ClientRequestName, ClientRequests, EndReason, MethodName, TopicName, Welcome, WireError } from "@minicode/protocol";
import { HostError, limitError, serverError } from "../errors";
import { stableJSON } from "../connector/frames";
import { VALUE_UNCHANGED, type CallOptions, type ClientRequestContext, type HostDataSource, type HostStatus, type MethodParams, type MethodResult, type OutboxEntry, type ReadOptions, type ReadResult, type SubscribeOptions, type Subscription, type SubscriptionHandlers, type TopicParams } from "../types";
import { createSlices, domains, methodHandlers, topicHandlers } from "./registry";
import type { MethodHandler, MockContext, TopicHandler, TopicItem, TopicSink } from "./state";
import type { ScenarioName } from "./scenario";
import type { Scheduler } from "./scheduler";
import { localWorld, remoteWorld, type FixtureWorld } from "./worldDescriptor";
import { mockLifecycle, type MockLifecycle } from "./domains/lifecycle";
import type { MockSlices } from "./state";
import type { Showcase } from "./showcase";

export interface MockHost extends HostDataSource { simulateReconnect(): void; readonly lifecycle: MockLifecycle }
export type WireValidator = (pointer: string, value: unknown) => string | null;

const has = (object: object, key: PropertyKey) => Object.prototype.hasOwnProperty.call(object, key);
function asHostError(error: unknown): HostError {
  return error instanceof HostError ? error : serverError("internal", error instanceof Error ? error.message : String(error));
}
function withAbort<T>(promise: Promise<T>, signal?: AbortSignal): Promise<T> {
  if (!signal) return promise;
  return new Promise((resolve, reject) => {
    const abort = () => reject(serverError("cancelled", "Request cancelled"));
    signal.addEventListener("abort", abort, { once: true });
    if (signal.aborted) abort();
    void promise.then(resolve, reject).finally(() => signal.removeEventListener("abort", abort));
  });
}

/**
 * `deviceId` makes the mock a paired device's connection: that device is listed (added when the
 * fixture lacks it) and is the only one it may rename (`auth.devices.update`). `app` is the app
 * the connection's hello states.
 */
export function createMockHost({ scenario, scheduler, validate, workspace, environmentId, clientKind = "desktop", deviceId, app = "minicode", accounts, visuals, showcase, valueUnchanged }: { scenario: ScenarioName; scheduler: Scheduler; validate?: WireValidator; workspace?: string; environmentId?: string; clientKind?: ClientKind; deviceId?: string; app?: string; accounts?: Partial<Record<AccountProvider, AccountsSnapshot>>; visuals?: boolean; showcase?: Pick<Showcase, "world" | "furnish" | "open">; valueUnchanged?: boolean }): MockHost {
  const fixture: FixtureWorld = { ...showcase?.world ?? localWorld(scenario), ...(visuals ? { visuals: true as const } : {}) };
  const world = { ...fixture, environmentId: environmentId ?? fixture.environmentId };
  const slices = createSlices(scenario, workspace, fixture);
  showcase?.furnish(slices);
  if (accounts) Object.assign(slices.accounts.pools, structuredClone(accounts));
  slices.backend.description.environmentId = world.environmentId;
  if (deviceId !== undefined && !slices.backend.devices.some(device => device.deviceId === deviceId))
    slices.backend.devices.push({ deviceId, app, name: deviceId, kind: clientKind === "desktop" || clientKind === "mobile" || clientKind === "web" ? clientKind : "unknown", createdAt: 0, lastSeenAt: 0, online: true });
  const worlds = new Map<string, { world: FixtureWorld; slices: MockSlices; initialized: boolean }>([[world.environmentId, { world, slices, initialized: false }]]);
  const methods = methodHandlers();
  const topics = topicHandlers();
  const description = slices.backend.description;
  description.capabilities = [...description.capabilities, "deflate-v1", "session-append-v1", ...(valueUnchanged ? [VALUE_UNCHANGED] : [])];
  const welcome: Welcome = {
    protocol: PROTOCOL_GENERATION, bootId: description.bootId, environmentId: description.environmentId,
    namespace: description.namespace, build: description.build, capabilities: description.capabilities,
    methods: Object.keys(METHOD_ATTRS).sort(), topics: Object.keys(TOPIC_ATTRS).sort(),
  };
  let status: HostStatus = { kind: "connecting" };
  const statusListeners = new Set<(status: HostStatus) => void>();
  const outbox: OutboxEntry[] = scenario === "stress" ? [{ commandId: "uncertain-demo", method: "sessions.send", state: "uncertain" }] : [];
  const outboxListeners = new Set<(entries: readonly OutboxEntry[]) => void>();
  const receipts = new Map<string, { signature: string; result: Promise<unknown> }>();
  const outboxCalls = new Map<string, { method: MethodName; params: MethodParams<MethodName>; env?: string }>();
  const commandKey = (env: string | undefined, commandId: string) => stableJSON([localEnv(env) ?? welcome.environmentId, commandId]);
  if (scenario === "stress") {
    // The stress turn's response is lost, but its committed receipt survives.
    const session = slices.sessions.get("session-rich")!;
    const params = { sessionId: session.session.id, text: "Continue the review" };
    const key = commandKey(undefined, "uncertain-demo");
    outboxCalls.set(key, { method: "sessions.send", params });
    receipts.set(key, { signature: stableJSON({ method: "sessions.send", params }), result: Promise.resolve({ commandId: "uncertain-demo", sessionId: session.session.id, revision: session.revision }) });
  }
  type OpenSubscription = {
    topic: TopicName; env?: string; params: TopicParams<TopicName>;
    deliver(item: TopicItem<TopicName>): void; reopen(cursor?: string): void; end(reason: EndReason): void;
    /** Its topic handler has run, so its snapshot already holds every earlier change. */
    started(): boolean;
  };
  const subscriptions = new Set<OpenSubscription>();
  type RequestHandler = (params: ClientRequests[ClientRequestName]["params"], context: ClientRequestContext) => Promise<ClientRequests[ClientRequestName]["result"]>;
  const requestHandlers = new Map<ClientRequestName, RequestHandler>();
  type PendingRequest = {
    kind: ClientRequestName; params: ClientRequests[ClientRequestName]["params"];
    context: ClientRequestContext; active: boolean; answering: boolean;
    resolve(value: ClientRequests[ClientRequestName]["result"]): void; reject(error: HostError): void;
    cancelExpiry(): void; cleanup?(): void;
  };
  const pendingRequests = new Set<PendingRequest>();
  function setStatus(next: HostStatus) {
    status = next;
    for (const listener of statusListeners) listener(next);
  }
  let opens = 0;
  /**
   * The welcome of each open, under a fresh `connectionId` as the daemon mints one per upgrade
   * (`c<n>`, backend D254); a paired device's connection gets that device's identity as this
   * machine keeps it (D252).
   */
  function opened(): Welcome {
    const connection = { ...welcome, connectionId: `c${++opens}` };
    const device = deviceId === undefined ? undefined : slices.backend.devices.find(entry => entry.deviceId === deviceId);
    if (!device) return connection;
    return { ...connection, device: { name: device.name, ...(device.icon == null ? {} : { icon: device.icon }), updatedAt: slices.backend.identityAt[device.deviceId] ?? 0 } };
  }
  scheduler.setTimeout(() => setStatus({ kind: "open", welcome: opened() }), 0);
  function localEnv(env?: string): string | undefined { return env === welcome.environmentId ? undefined : env; }
  function checkEnvironment(remote: boolean, env?: string) {
    if (localEnv(env) === undefined) return;
    if (!remote) throw serverError("forbidden", "This operation is local only", "local_only");
    const machine = slices.machines.rows.find(row => row.environmentId === env);
    if (!machine) throw serverError("not_found", `Unknown environment ${env}`, "unknown_environment");
    if (machine.connection !== "connected" || worlds.get(env!)?.slices.environments.online === false) throw serverError("unavailable", `Environment ${env} is offline`, "environment_offline");
  }
  function validateItem<T extends TopicName>(topic: T, item: TopicItem<T>) {
    if (item.kind !== "snapshot" && item.kind !== "event") return;
    const error = validate?.(`#/topics/${topic}/${item.kind}`, item.data);
    if (error) throw new HostError(`${topic} ${item.kind} at ${error}`, { kind: "protocol" });
  }
  function finishRequest(request: PendingRequest, error?: HostError, result?: ClientRequests[ClientRequestName]["result"]) {
    if (!request.active) return;
    request.active = false;
    request.cancelExpiry();
    request.cleanup?.();
    pendingRequests.delete(request);
    if (error) request.reject(error);
    else request.resolve(result!);
  }
  function answerRequest(request: PendingRequest) {
    const handler = requestHandlers.get(request.kind);
    if (!request.active || request.answering || !handler || scheduler.now() >= request.context.expiresAt) return;
    request.answering = true;
    scheduler.setTimeout(() => {
      if (!request.active) return;
      void Promise.resolve().then(() => handler(request.params, { ...request.context })).then((result) => {
        if (!request.active) return;
        if (request.kind === "ssh.prompt") {
          const answer = (result as ClientRequests["ssh.prompt"]["result"]).answer;
          // docs/protocol.md, SSH prompts: one line, 8,192 bytes, 120 seconds.
          const bytes = typeof answer === "string" ? new TextEncoder().encode(answer).length : 0;
          let refusal: HostError | undefined;
          if (bytes > 8192) refusal = limitError("ssh_answer_bytes", 8192, bytes, "SSH answer is too long;");
          else if (typeof answer !== "string" || /[\r\n\0]/.test(answer) ||
            ((request.params as ClientRequests["ssh.prompt"]["params"]).kind === "hostKey" && answer !== "yes" && answer !== "no"))
            refusal = serverError("bad_request", "SSH answer must be one line; host keys require yes or no", "invalid_answer");
          if (refusal) {
            request.context.refused = refusal.wire;
            request.answering = false;
            answerRequest(request);
            return;
          }
        }
        finishRequest(request, undefined, result);
      }, (error: unknown) => finishRequest(request, asHostError(error)));
    }, 0);
  }
  function context(env?: string): MockContext {
    const bound = worlds.get(localEnv(env) ?? world.environmentId)!;
    return {
      scenario, scheduler, clientKind, deviceId, app, env: localEnv(env), world: bound.world,
      slice: (key) => bound.slices[key],
      environment(id, online) {
        let entry = worlds.get(id);
        if (!entry) {
          const fixture = remoteWorld(scenario, id);
          entry = { world: fixture, slices: createSlices(scenario, undefined, fixture), initialized: false };
          worlds.set(id, entry);
        }
        if (online !== undefined) entry.slices.environments.online = online;
        const ctx = context(id);
        if (!entry.initialized) { entry.initialized = true; for (const domain of domains) domain.initialize?.(ctx); }
        return ctx;
      },
      disconnectEnvironment(id) {
        const entry = worlds.get(id);
        if (entry) entry.slices.environments.online = false;
        for (const subscription of [...subscriptions]) if (subscription.env === id) subscription.end("environment_offline");
      },
      publish(topic, matches, item) {
        validateItem(topic, item);
        for (const subscription of subscriptions) {
          if (subscription.started() && subscription.topic === topic && subscription.env === localEnv(env) && matches(subscription.params as TopicParams<typeof topic>))
            subscription.deliver(item as TopicItem<TopicName>);
        }
      },
      requestClient(kind, params, signal) {
        // Backend D327 (runtime clients.rs `duties`): only desktop, web and bridge clients declare the editor duty; with none attached nobody holds an editor.
        if (kind === "editorPreflight" && !["desktop", "web", "bridge"].includes(clientKind))
          return Promise.resolve({ blockers: [] } as ClientRequests[typeof kind]["result"]);
        return new Promise((resolve, reject) => {
          // docs/protocol.md: client_request_ms is 5 s for editorPreflight; SSH prompts expire after 120 s.
          const ttl = kind === "ssh.prompt" ? 120_000 : 5_000;
          const request: PendingRequest = {
            kind, params, context: { requestId: crypto.randomUUID(), expiresAt: scheduler.now() + ttl,
              origin: { environmentId: world.environmentId, name: slices.backend.description.hostName } },
            active: true, answering: false,
            resolve: (result) => resolve(result as ClientRequests[typeof kind]["result"]), reject,
            cancelExpiry: () => {},
          };
          request.cancelExpiry = scheduler.setTimeout(() => finishRequest(request, serverError(
            kind === "ssh.prompt" ? "interaction_required" : "timeout", "Client request expired",
          )), ttl);
          pendingRequests.add(request);
          const abort = () => finishRequest(request, serverError("cancelled", "Client request cancelled"));
          signal?.addEventListener("abort", abort, { once: true });
          request.cleanup = () => signal?.removeEventListener("abort", abort);
          if (signal?.aborted) abort();
          else answerRequest(request);
        });
      },
      fail(code, reason, message, limit): never { throw serverError(code, message, reason, limit); },
    };
  }
  async function call<M extends MethodName>(method: M, params: MethodParams<M>, options: CallOptions = {}): Promise<MethodResult<M>> {
    if (options.signal?.aborted) throw serverError("cancelled", "Request cancelled");
    if (!has(METHOD_ATTRS, method)) throw serverError("not_found", `Unknown method ${method}`, "unknown_method");
    const attrs = METHOD_ATTRS[method];
    if (!attrs.webview) throw serverError("forbidden", `Socket-only method ${method}`, "socket_only");
    checkEnvironment(attrs.remote, options.env);
    if (method === "automations.upsert") {
      const { automation } = params as MethodParams<"automations.upsert">;
      if (automation && typeof automation === "object" && !Array.isArray(automation)) {
        if (automation.triggers === undefined)
          throw serverError("bad_request", "automations.upsert params at automation: missing field `triggers`");
        if (!Array.isArray(automation.triggers))
          throw serverError("bad_request", "automations.upsert params at automation.triggers: expected an array");
      }
    }
    const error = validate?.(`#/methods/${method}/params`, params);
    if (error) throw serverError("bad_request", `${method} params at ${error}`);
    const handler = methods[method] as MethodHandler<M> | undefined;
    if (!handler) throw serverError("unsupported", `mock host has no handler for ${method}`, "mock_unimplemented");
    const commandId = attrs.command ? options.commandId ?? crypto.randomUUID() : undefined;
    const payload = structuredClone(params);
    const signature = stableJSON({ method, params: payload });
    const key = stableJSON([localEnv(options.env) ?? welcome.environmentId, commandId]);
    if (commandId !== undefined) {
      const stored = receipts.get(key);
      if (stored) {
        if (stored.signature !== signature) throw serverError("conflict", "Command ID has different params", "command_signature_mismatch");
        return withAbort(stored.result as Promise<MethodResult<M>>, options.signal);
      }
    }
    const result = Promise.resolve().then(() => {
      if (options.signal?.aborted) throw serverError("cancelled", "Request cancelled");
      return handler(context(options.env), payload, { commandId, signal: options.signal });
    }).catch((error: unknown) => {
      const failure = asHostError(error);
      if (commandId !== undefined) {
        if (!failure.uncertain) {
          if (receipts.get(key)?.result === result) receipts.delete(key);
        } else {
          outboxCalls.set(key, { method, params: payload, env: options.env });
          if (!outbox.some(entry => commandKey(entry.env, entry.commandId) === key)) {
            outbox.push({ commandId, method: method as OutboxEntry["method"], env: options.env, state: "uncertain", error: failure.wire });
            for (const listener of outboxListeners) listener(outbox);
          }
        }
      }
      throw failure;
    });
    if (commandId !== undefined) receipts.set(key, { signature, result });
    return withAbort(result, options.signal);
  }
  async function read<M extends MethodName>(this: Pick<HostDataSource, "call">, method: M, params: MethodParams<M>, options: ReadOptions = {}): Promise<ReadResult<M>> {
    const { have: _have, ...callOptions } = options;
    return { unchanged: false, value: await this.call(method, params, callOptions) };
  }
  function subscribe<T extends TopicName>(topic: T, params: TopicParams<T>, handlers: SubscriptionHandlers<T>, options: SubscribeOptions = {}): Subscription {
    let closed = false;
    let ending = false;
    let generation = 0;
    let source: ReturnType<TopicHandler<T>> | undefined;
    let startedGeneration = -1;
    let endSent = false;
    let cursor = options.cursor;
    const answersUnchanged = has(TOPIC_ATTRS, topic) && TOPIC_ATTRS[topic].kind === "value" && localEnv(options.env) === undefined
      && handlers.unchanged !== undefined && welcome.capabilities.includes(VALUE_UNCHANGED);
    let have = answersUnchanged ? options.have : undefined;
    const cancels = new Set<() => void>();
    function queue(fn: () => void, current = generation) {
      const cancel = scheduler.setTimeout(() => {
        cancels.delete(cancel);
        if (!closed && current === generation) fn();
      }, 0);
      cancels.add(cancel);
    }
    function retire() {
      generation++;
      for (const cancel of cancels) cancel();
      cancels.clear();
      source?.close();
      source = undefined;
    }
    function end(reason: EndReason, resumeCursor?: string, error?: WireError) {
      if (closed) return;
      closed = true;
      subscriptions.delete(entry);
      retire();
      scheduler.setTimeout(() => {
        if (endSent) return;
        endSent = true;
        if (error) handlers.error?.(error);
        handlers.end?.(reason, resumeCursor);
      }, 0);
    }
    function deliver(item: TopicItem<T>) {
      if (closed || ending) return;
      validateItem(topic, item);
      const copy = structuredClone(item);
      queue(() => {
        if (copy.kind === "snapshot") {
          cursor = copy.cursor;
          if (have === undefined) { handlers.snapshot(copy.data, copy.cursor); return; }
          const digest = stableJSON(copy.data);
          if (digest === have) handlers.unchanged!(copy.cursor, digest);
          else { have = digest; handlers.snapshot(copy.data, copy.cursor, digest); }
        }
        else if (copy.kind === "event") {
          cursor = copy.cursor;
          if (have === undefined) handlers.event(copy.data, copy.cursor);
          else { have = stableJSON(copy.data); handlers.event(copy.data, copy.cursor, have); }
        }
        else if (copy.kind === "output") handlers.output?.(copy.offset, copy.bytes);
        else handlers.replay?.(copy.bytes);
      });
    }
    function reopen(resumeCursor?: string) {
      if (closed || ending) return;
      retire();
      cursor = resumeCursor;
      queue(() => {
        if (!has(TOPIC_ATTRS, topic)) { end("not_found"); return; }
        const attrs = TOPIC_ATTRS[topic];
        if (!attrs.webview) { end("forbidden"); return; }
        try { checkEnvironment(attrs.remote, options.env); }
        catch (error) {
          end(error instanceof HostError && error.wire?.reason === "environment_offline" ? "environment_offline" : error instanceof HostError && error.wire?.code === "forbidden" ? "forbidden" : "not_found");
          return;
        }
        const opened = options.paramsOnOpen ? options.paramsOnOpen() as TopicParams<T> : params;
        if (validate?.(`#/topics/${topic}/params`, opened)) { end("not_found"); return; }
        const handler = topics[topic] as TopicHandler<T> | undefined;
        if (!handler) { end("failed"); return; }
        const current = generation;
        const sink: TopicSink<T> = {
          snapshot: (data, cursor) => { if (current === generation) deliver({ kind: "snapshot", data, cursor }); },
          event: (data, cursor) => { if (current === generation) deliver({ kind: "event", data, cursor }); },
          output: (offset, bytes) => { if (current === generation) deliver({ kind: "output", offset, bytes }); },
          replay: (bytes) => { if (current === generation) deliver({ kind: "replay", bytes }); },
          end(reason, resumeCursor, error) {
            if (current !== generation || closed || ending) return;
            if (reason === "overflow" || reason === "gap") queue(() => { if (error) handlers.error?.(error); reopen(reason === "gap" ? undefined : resumeCursor ?? cursor); });
            else {
              ending = true;
              queue(() => end(reason, resumeCursor, error), current);
            }
          },
        };
        startedGeneration = current;
        try {
          const started = handler(context(options.env), opened, sink, { cursor });
          if (closed || current !== generation) started.close();
          else source = started;
        } catch (error) {
          if (error instanceof HostError && error.kind === "protocol") throw error;
          const failure = asHostError(error);
          const code = failure.wire?.code;
          end(code === "not_found" || code === "forbidden" || code === "limit_exceeded" ? code : "failed", undefined, failure.wire);
        }
      });
    }
    const entry: OpenSubscription = {
      topic, env: localEnv(options.env), params,
      deliver: (item) => deliver(item as TopicItem<T>), reopen, end, started: () => startedGeneration === generation,
    };
    subscriptions.add(entry);
    reopen(cursor);
    return {
      close: () => end("unsubscribed"),
      restart() { if (have !== undefined) have = ""; reopen(); },
      input(bytes, frame) {
        if (!closed && !ending) source?.input?.(bytes.slice(), frame);
      },
    };
  }
  worlds.get(world.environmentId)!.initialized = true;
  for (const domain of domains) domain.initialize?.(context());
  showcase?.open(context());
  return {
    lifecycle: mockLifecycle(context()),
    get status() { return status; },
    onStatus(listener) { statusListeners.add(listener); return () => { statusListeners.delete(listener); }; },
    call, read, subscribe,
    onClientRequest(kind, handler) {
      const wrapped: RequestHandler = (params, context) => handler(params as ClientRequests[typeof kind]["params"], context);
      requestHandlers.set(kind, wrapped);
      for (const request of pendingRequests) if (request.kind === kind) answerRequest(request);
      return () => { if (requestHandlers.get(kind) === wrapped) requestHandlers.delete(kind); };
    },
    get outbox() { return outbox; },
    onOutbox(listener) { outboxListeners.add(listener); return () => { outboxListeners.delete(listener); }; },
    async retry(commandId) {
      const entry = outbox.find(entry => entry.commandId === commandId);
      const key = commandKey(entry?.env, commandId);
      const pending = outboxCalls.get(key);
      if (!entry || !pending) throw serverError("not_found", `Unknown command ${commandId}`);
      await call(pending.method, pending.params, { env: pending.env, commandId });
      const at = outbox.indexOf(entry);
      if (at >= 0) {
        outbox.splice(at, 1); outboxCalls.delete(key);
        for (const listener of outboxListeners) listener(outbox);
      }
    },
    simulateReconnect() {
      setStatus({ kind: "reconnecting", attempt: 1, lastError: { reason: "disconnected", message: "Mock connection interrupted" }, nextRetryAt: scheduler.now() });
      // Presentation requests belong to the original connection.
      for (const request of pendingRequests) finishRequest(request, new HostError("Client request withdrawn", { kind: "disconnected" }));
      scheduler.setTimeout(() => {
        setStatus({ kind: "open", welcome: opened() });
        for (const subscription of subscriptions) subscription.reopen();
      }, 0);
    },
  };
}
