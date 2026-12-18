import type { ClientRequestName, ClientRequests, EndReason, MethodName, TopicName } from "@minicode/protocol";
import { HostError, serverError } from "../errors";
import type { CallOptions, ClientRequestContext, HostDataSource, HostStatus, MethodParams, MethodResult, OutboxEntry, ReadOptions, ReadResult, SubscribeOptions, Subscription, SubscriptionHandlers, TopicParams } from "../types";

type Route = {
  source: HostDataSource; environmentId?: string; machines: Set<string>;
  cleanup: Array<() => void>; subscriptions: Set<(reason: EndReason) => void>;
  origin?: { name: string; baseUrl?: string };
};
type Registration = { attach(route: Route): void; detach(route: Route): void };
export interface Router extends HostDataSource {
  addPeer(environmentId: string, source: HostDataSource, origin?: { name: string; baseUrl?: string }): void;
  removePeer(environmentId: string): void;
  peers(): Array<{ environmentId: string; status: HostStatus }>;
  onPeers(listener: () => void): () => void;
}

export interface RouterOptions {
  /** This computer's daemon; calls without an env go to it. A router without one serves only peers. */
  primary?: HostDataSource;
  /** "fail" rejects calls to a peer that isn't open and ends its subscriptions; "queue" leaves both to the peer's connector. */
  peerOffline?: "fail" | "queue";
  /** Explicit local setup may be absent while paired machines remain usable. */
  primaryFallback?: "peers";
}

const noPeers: HostStatus = { kind: "failed", reason: "no_machines", message: "No machine is added" };
const statusRank: Record<HostStatus["kind"], number> = { open: 0, connecting: 1, reconnecting: 2, failed: 3 };
const envRequired = () => serverError("bad_request", "Pick a machine for this call.", "env_required");

export function createRouter({ primary, peerOffline = "fail", primaryFallback }: RouterOptions = {}): Router {
  const peerRoutes = new Map<string, Route>();
  const peerListeners = new Set<() => void>();
  const outboxListeners = new Set<(entries: readonly OutboxEntry[]) => void>();
  const statusListeners = new Set<(status: HostStatus) => void>();
  const registrations = new Set<Registration>();
  const home: Route | undefined = primary && { source: primary, machines: new Set(), cleanup: [], subscriptions: new Set() };
  const routes = () => home ? [home, ...peerRoutes.values()] : [...peerRoutes.values()];
  const outbox = () => routes().flatMap(route => [...route.source.outbox]);
  let peerStatus = bestPeerStatus();
  let publishedStatus = primary?.status ?? peerStatus;
  // A command stays with where it went: the primary, or whichever route serves that peer
  // environment now, so a re-paired peer's replacement receives its retry and the primary never does.
  const commandRoutes = new Map<string, { peer?: string }>();
  const commandKey = (id: string, env?: string) => JSON.stringify([env, id]);
  const captureRoute = (route: Route) => ({ peer: route === home ? undefined : route.environmentId });
  const capturedRoute = (target: { peer?: string }) => target.peer === undefined ? home : peerRoutes.get(target.peer);
  function aggregateStatus(): HostStatus {
    const status = primary?.status;
    return status && !(primaryFallback && status.kind === "failed" && (status.reason === "not_installed" || status.reason === "stopped")) ? status : peerStatus;
  }
  function publishStatus() {
    const next = aggregateStatus();
    if (next === publishedStatus) return;
    publishedStatus = next;
    for (const listener of statusListeners) listener(next);
  }
  function bestPeerStatus(): HostStatus {
    let best: HostStatus | undefined;
    for (const route of peerRoutes.values()) if (!best || statusRank[route.source.status.kind] < statusRank[best.kind]) best = route.source.status;
    return best ?? noPeers;
  }
  function peersChanged() {
    for (const listener of peerListeners) listener();
    if (home && !primaryFallback) return;
    const next = bestPeerStatus();
    if (next === peerStatus) return;
    peerStatus = next;
    if (home) { publishStatus(); return; }
    for (const listener of statusListeners) listener(next);
  }
  function outboxChanged() { const entries = outbox(); for (const listener of outboxListeners) listener(entries); }
  function watch(route: Route) {
    function statusChanged(status: HostStatus) {
      if (status.kind === "open" && route === home) route.environmentId = status.welcome.environmentId;
      if (route === home && primaryFallback) publishStatus();
      if (route !== home) {
        if (peerOffline === "fail" && status.kind !== "open") for (const end of [...route.subscriptions]) end("environment_offline");
        peersChanged();
      }
    }
    route.cleanup.push(route.source.onStatus(statusChanged), route.source.onOutbox(outboxChanged));
    if (route === home) {
      if (route.source.status.kind === "open") route.environmentId = route.source.status.welcome.environmentId;
      const machines = route.source.subscribe("machines", {}, {
        snapshot(rows) { route.machines = new Set(rows.map(row => row.environmentId)); },
        event(rows) { route.machines = new Set(rows.map(row => row.environmentId)); },
      });
      route.cleanup.push(() => machines.close());
    }
    for (const registration of registrations) registration.attach(route);
  }
  /** A paired peer's own SSH machines are never routable (root D03); only the primary forwards. */
  function dispatch(env?: string): Route | undefined {
    if (primaryFallback && env !== undefined) {
      if (home?.source.status.kind === "open" && home.source.status.welcome.environmentId === env) return home;
      const peer = peerRoutes.get(env);
      return peer?.source.status.kind === "open" && peer.source.status.welcome.environmentId === env ? peer : undefined;
    }
    if (env === undefined || env === home?.environmentId) return home;
    return peerRoutes.get(env) ?? (home?.machines.has(env) ? home : undefined);
  }
  function offline(route: Route) { return peerOffline === "fail" && route !== home && route.source.status.kind !== "open"; }
  function unreachable(env?: string) { return serverError("unavailable", `Environment ${env} is offline`, "environment_offline"); }
  // An already sent command whose machine is unreachable says nothing new about whether it ran.
  function stillUnknown(env?: string) { return new HostError(`Environment ${env} is offline; the earlier outcome is still unknown`, { kind: "disconnected", uncertain: true }); }
  function call<M extends MethodName>(method: M, params: MethodParams<M>, options?: CallOptions): Promise<MethodResult<M>> {
    if (options?.env === undefined && !home) return Promise.reject(envRequired());
    const key = primaryFallback && options?.commandId ? commandKey(options.commandId, options.env) : undefined;
    const captured = key ? commandRoutes.get(key) : undefined;
    const route = captured ? capturedRoute(captured) : dispatch(options?.env);
    if (!route || offline(route)) return Promise.reject(captured ? stillUnknown(options?.env) : unreachable(options?.env));
    if (!key) return route.source.call(method, params, options);
    commandRoutes.set(key, captured ?? captureRoute(route));
    return route.source.call(method, params, options).then(value => { commandRoutes.delete(key); return value; }, error => {
      const uncertain = error instanceof HostError && error.uncertain;
      const confirmed = error instanceof HostError && error.wire && !error.uncertain;
      if (!uncertain && (!captured || confirmed)) commandRoutes.delete(key);
      throw error;
    });
  }
  function read<M extends MethodName>(method: M, params: MethodParams<M>, options?: ReadOptions): Promise<ReadResult<M>> {
    if (options?.env === undefined && !home) return Promise.reject(envRequired());
    const route = dispatch(options?.env);
    if (!route || offline(route)) return Promise.reject(unreachable(options?.env));
    return route.source.read(method, params, options);
  }
  function subscribe<T extends TopicName>(topic: T, params: TopicParams<T>, handlers: SubscriptionHandlers<T>, options?: SubscribeOptions): Subscription {
    const route = dispatch(options?.env);
    if (route && route === home) return route.source.subscribe(topic, params, handlers, options);
    let ended = false;
    let subscription: Subscription | undefined;
    function end(reason: EndReason, cursor?: string) {
      if (ended) return;
      ended = true;
      route?.subscriptions.delete(end);
      subscription?.close();
      void Promise.resolve().then(() => handlers.end?.(reason, cursor));
    }
    route?.subscriptions.add(end);
    if (options?.env === undefined) {
      const wire = envRequired().wire!;
      void Promise.resolve().then(() => handlers.error?.(wire));
      end("failed");
    } else if (!route || offline(route)) end("environment_offline");
    else {
      const opened = route.source.subscribe(topic, params, {
        snapshot: (data, cursor, digest) => { if (!ended) handlers.snapshot(data, cursor, digest); },
        event: (data, cursor, digest) => { if (!ended) handlers.event(data, cursor, digest); },
        ...handlers.unchanged ? { unchanged: (cursor: string, digest: string) => { if (!ended) handlers.unchanged?.(cursor, digest); } } : {},
        end,
        error: wire => { if (!ended) handlers.error?.(wire); },
        output: (offset, bytes) => { if (!ended) handlers.output?.(offset, bytes); },
        replay: bytes => { if (!ended) handlers.replay?.(bytes); },
      }, options);
      if (ended) opened.close();
      else subscription = opened;
    }
    return {
      close: () => end("unsubscribed"),
      restart: () => { if (!ended) subscription?.restart(); },
      input: (bytes, options) => { if (!ended) subscription?.input(bytes, options); },
    };
  }
  function onClientRequest<K extends ClientRequestName>(kind: K, handler: (params: ClientRequests[K]["params"], context: ClientRequestContext) => Promise<ClientRequests[K]["result"]>): () => void {
    const stops = new Map<Route, () => void>();
    const registration: Registration = {
      attach(route) {
        stops.set(route, route.source.onClientRequest(kind, async (params, context) => {
          context = { ...context, origin: {
            environmentId: route.environmentId ?? context.origin.environmentId,
            name: route.origin?.name ?? context.origin.name,
            ...(route.origin?.baseUrl ? { baseUrl: route.origin.baseUrl } : {}),
          } };
          if (route === home || kind !== "editorPreflight") return handler(params, context);
          const prefix = `remote://${route.environmentId}/`;
          const request = params as ClientRequests["editorPreflight"]["params"];
          const paths = request.paths.map(path => path.startsWith("remote://") ? path : prefix + path.replace(/^\//, ""));
          const result = await handler({ ...request, paths } as ClientRequests[K]["params"], context) as ClientRequests["editorPreflight"]["result"];
          return { ...result, blockers: result.blockers.map(blocker => ({ ...blocker, path: blocker.path.startsWith(prefix) ? blocker.path.slice(prefix.length - 1) : blocker.path })) } as ClientRequests[K]["result"];
        }));
      },
      detach(route) { stops.get(route)?.(); stops.delete(route); },
    };
    registrations.add(registration);
    for (const route of routes()) registration.attach(route);
    return () => { registrations.delete(registration); for (const route of [...stops.keys()]) registration.detach(route); };
  }
  function removePeer(environmentId: string) {
    const route = peerRoutes.get(environmentId);
    if (!route) return;
    peerRoutes.delete(environmentId);
    for (const end of [...route.subscriptions]) end("environment_offline");
    for (const cleanup of route.cleanup) cleanup();
    for (const registration of registrations) registration.detach(route);
    peersChanged(); outboxChanged();
  }
  if (home) watch(home);
  return {
    get status() { return primaryFallback ? aggregateStatus() : primary ? primary.status : peerStatus; },
    onStatus(listener) {
      if (primary && !primaryFallback) return primary.onStatus(listener);
      statusListeners.add(listener); return () => { statusListeners.delete(listener); };
    },
    call, read, subscribe, onClientRequest,
    get outbox() { return outbox(); },
    onOutbox(listener) { outboxListeners.add(listener); return () => { outboxListeners.delete(listener); }; },
    retry(commandId, env) {
      if (env === undefined && !home) return Promise.reject(envRequired());
      const key = primaryFallback ? commandKey(commandId, env) : undefined;
      const captured = key ? commandRoutes.get(key) : undefined;
      const route = captured ? capturedRoute(captured) : dispatch(env);
      if (!route || offline(route)) return Promise.reject(captured ? stillUnknown(env) : unreachable(env));
      if (key) commandRoutes.set(key, captured ?? captureRoute(route));
      const retried = route.source.retry(commandId, env);
      if (!key) return retried;
      return retried.then(value => { commandRoutes.delete(key); return value; }, error => {
        if (error instanceof HostError && error.wire && !error.uncertain) commandRoutes.delete(key);
        throw error;
      });
    },
    addPeer(environmentId, source, origin) {
      if (peerRoutes.has(environmentId)) removePeer(environmentId);
      const route: Route = { source, environmentId, origin, machines: new Set(), cleanup: [], subscriptions: new Set() };
      peerRoutes.set(environmentId, route);
      watch(route);
      peersChanged(); outboxChanged();
    },
    removePeer,
    peers: () => [...peerRoutes].map(([environmentId, route]) => ({ environmentId, status: route.source.status })),
    onPeers(listener) { peerListeners.add(listener); return () => { peerListeners.delete(listener); }; },
  };
}
