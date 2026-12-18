import {
  composerStopScope, descendantsOf, planCancel, stopAllMessage, watchActiveAgents,
  type ActiveAgent, type ComposerStopScope, type AgentRow,
} from "@minicode/core";
import type { Client, ClientWrite, CommandResult, IndexState, Lease, MachineAccess, ReadState, SessionRef } from "@minicode/client";
import type { HostSession, WatchedRow, WatchedSessions } from "@minicode/protocol";
import { listFailureCopy } from "./copy";

export type BackgroundStopKeyStyle = "desktop" | "mobile";
export type BackgroundStopState = {
  key: string;
  session: ReadState<HostSession>;
  agents: ReadState<WatchedSessions>;
  active: ReadState<readonly ActiveAgent[]>;
  scope: ComposerStopScope;
  ready: boolean;
  confirmable: boolean;
  title: "Stop all work?";
  action: "Stop all";
  errorTitle: "Backend session";
  body?: string;
  command?: CommandResult<ClientWrite>;
  error?: string;
};
export interface BackgroundStops {
  acquire(target: SessionRef): Lease<BackgroundStopState>;
  confirm(target: SessionRef): Promise<CommandResult<ClientWrite> | undefined>;
  retry(target: SessionRef): Promise<CommandResult<ClientWrite> | undefined>;
  dispose(): void;
}

type Environment = {
  id: string; entries: Set<Entry>; index: Lease<IndexState>; active: ReadState<readonly ActiveAgent[]>;
  generation: number; online: boolean; error?: string; stopActive(): void; stopIndex(): void; stopStatus(): void;
};
type Entry = {
  target: SessionRef; key: string; environment: Environment; refs: number; dispatching: boolean; readsClosed: boolean;
  session: Lease<ReadState<HostSession>>; agents: Lease<ReadState<WatchedSessions>>;
  state: BackgroundStopState; listeners: Set<() => void>; stopSession(): void; stopAgents(): void;
};
const retained = <T>(state: ReadState<T>): T | undefined => state.kind === "live" || state.kind === "stale" ? state.value : state.kind === "error" ? state.previous : undefined;
const keyOf = (ref: SessionRef) => JSON.stringify([ref.environmentId, ref.sessionId]);

/** Source-owned delivery and live scope only; each surface owns its confirmation's lifetime. */
export function createBackgroundStops({ client, machines, keyStyle = "desktop" }: { client: Client; machines: MachineAccess; keyStyle?: BackgroundStopKeyStyle }): BackgroundStops {
  const entries = new Map<string, Entry>(), environments = new Map<string, Environment>();
  let disposed = false;
  const abort = new AbortController();
  const commandKey = (ref: SessionRef) => keyStyle === "mobile" ? `${keyOf(ref)}:backgroundstop` : JSON.stringify([ref.environmentId, ref.sessionId, "background-stop"]);
  const current = (entry: Entry) => !disposed && entries.get(keyOf(entry.target)) === entry;
  const commandOf = (entry: Entry) => client.commands.getSnapshot().get(entry.key);
  const locked = (entry: Entry) => entry.dispatching || commandOf(entry)?.kind === "pending" || commandOf(entry)?.kind === "uncertain";
  const closeReads = (entry: Entry) => {
    if (entry.readsClosed) return;
    entry.readsClosed = true;
    entry.stopSession(); entry.stopAgents(); entry.session.release(); entry.agents.release();
    const env = entry.environment;
    env.entries.delete(entry);
    if (env.entries.size) return;
    environments.delete(env.id); env.generation++;
    env.stopActive(); env.stopStatus(); env.stopIndex(); env.index.release();
  };
  const collect = (entry: Entry) => {
    if (entry.refs || locked(entry) || !current(entry)) return;
    entries.delete(keyOf(entry.target)); closeReads(entry); entry.listeners.clear();
  };
  const refresh = (entry: Entry) => {
    if (!current(entry)) return;
    const env = entry.environment, index = env.index.getSnapshot();
    const session = entry.session.getSnapshot(), agents = entry.agents.getSnapshot();
    const value = retained(session), watched = retained(agents);
    const projects = new Set(index.projects.map(project => project.id));
    if (value) projects.add(value.projectId);
    const resolved = (id: string, row: WatchedRow): (AgentRow & Omit<WatchedRow, "harness"> & { harness?: string })[] => projects.has(row.projectId) ? [{ ...row, id, parentSessionId: row.parentSessionId ?? undefined, harness: row.harness ?? undefined }] : [];
    const direct = (watched?.sessions ?? []).flatMap(item => item.relation === "child" && item.row ? resolved(item.sessionId, item.row) : []);
    const known = new Set([entry.target.sessionId, ...direct.map(row => row.id)]);
    const feed = (retained(env.active) ?? []).flatMap(agent => known.has(agent.id) ? [] : resolved(agent.id, agent.row));
    const deeper = descendantsOf([...direct, ...feed], entry.target.sessionId).filter(row => !known.has(row.id));
    const seen = new Set<string>();
    const below = [...direct, ...deeper].filter(row => !seen.has(row.id) && !!seen.add(row.id));
    const scope = value && value.session.id === entry.target.sessionId ? composerStopScope({ ...value.session, busy: value.status === "running" || !!value.session.busy, backend: { sessionId: value.session.id } }, below) : { kind: "none" as const };
    const listed = index.error && listFailureCopy(index.error);
    const ready = !entry.readsClosed && machines.status(env.id).kind === "open" && session.kind === "live" && agents.kind === "live" && env.active.kind === "live" && index.loaded && !index.error;
    entry.state = { key: entry.key, session, agents, active: env.active, scope, ready, confirmable: ready && !locked(entry) && scope.kind === "idle-all" && scope.work.agents.length + scope.work.commands.length > 0,
      title: "Stop all work?", action: "Stop all", errorTitle: "Backend session",
      ...(scope.kind === "idle-all" ? { body: stopAllMessage(scope.work) } : {}),
      ...(commandOf(entry) ? { command: commandOf(entry) } : {}), ...(env.error ? { error: env.error } : listed ? { error: `${listed.title} · ${listed.detail}` } : {}),
    };
    for (const listener of [...entry.listeners]) listener();
    if (session.kind === "missing") closeReads(entry);
    collect(entry);
  };
  const refreshEnvironment = (env: Environment) => { for (const entry of [...env.entries]) refresh(entry); };
  const openEnvironment = (id: string) => {
    const old = environments.get(id);
    if (old) return old;
    const env: Environment = { id, entries: new Set(), index: client.indexes.acquire(id), active: { kind: "loading" }, generation: 0,
      online: machines.status(id).kind === "open", stopActive() {}, stopIndex() {}, stopStatus() {} };
    environments.set(id, env);
    const listen = () => {
      env.stopActive();
      const generation = ++env.generation;
      const live = () => !disposed && environments.get(id) === env && env.generation === generation;
      const previous = retained(env.active);
      env.active = previous ? { kind: "stale", value: previous, cause: "resync" } : { kind: "loading" };
      env.stopActive = watchActiveAgents({ subscribe(topic, params, handlers) { return machines.subscribe(topic, params, handlers, id); } }, {
        change(agents) { if (live()) { env.error = undefined; env.active = { kind: "live", value: agents }; refreshEnvironment(env); } },
        end(reason) { if (live()) { if (reason === "environment_offline") env.online = false; env.error = `Active agents unavailable: ${reason}`; const known = retained(env.active); env.active = known ? { kind: "stale", value: known, cause: "offline" } : { kind: "error", message: reason }; refreshEnvironment(env); } },
      }, id);
    };
    env.stopIndex = env.index.subscribe(() => refreshEnvironment(env));
    env.stopStatus = machines.subscribeStatus(id, status => {
      const opened = status.kind === "open";
      if (opened && !env.online) listen();
      if (!opened) { const known = retained(env.active); if (known) env.active = { kind: "stale", value: known, cause: "offline" }; }
      env.online = opened; refreshEnvironment(env);
    });
    listen();
    return env;
  };
  const open = (target: SessionRef): Entry => {
    const ref = Object.freeze({ ...target }), environment = openEnvironment(ref.environmentId);
    const session = client.sessions.acquire(ref, { view: "chat", retention: "transient" }), agents = client.agents.acquire(ref);
    const entry: Entry = { target: ref, key: commandKey(ref), environment, refs: 1, dispatching: false, readsClosed: false,
      session, agents,
      state: { key: commandKey(ref), session: session.getSnapshot(), agents: agents.getSnapshot(), active: environment.active, scope: { kind: "none" }, ready: false, confirmable: false, title: "Stop all work?", action: "Stop all", errorTitle: "Backend session" },
      listeners: new Set(), stopSession() {}, stopAgents() {} };
    entries.set(keyOf(ref), entry); environment.entries.add(entry);
    entry.stopSession = entry.session.subscribe(() => refresh(entry));
    entry.stopAgents = entry.agents.subscribe(() => refresh(entry));
    refresh(entry);
    return entry;
  };
  const stopCommands = client.commands.subscribe(() => { for (const entry of [...entries.values()]) refresh(entry); });
  const deliver = async (entry: Entry, retry: boolean): Promise<CommandResult<ClientWrite> | undefined> => {
    entry.dispatching = true; refresh(entry);
    try {
      if (retry) return await client.commands.retry(entry.key);
      const value = retained(entry.state.session)!;
      const params = planCancel(value, true)!;
      return await client.commands.execute(entry.key, entry.target.environmentId, "sessions.cancel", params, { signal: abort.signal });
    } finally {
      if (current(entry)) { entry.dispatching = false; refresh(entry); }
    }
  };
  return {
    acquire(target) {
      if (disposed) throw new Error("MiniBot source is disposed");
      let entry = entries.get(keyOf(target));
      if (entry) entry.refs++; else entry = open(target);
      const held = entry, listeners = new Set<() => void>();
      let released = false;
      return { getSnapshot: () => held.state,
        subscribe(fn) { if (released || disposed) return () => {}; listeners.add(fn); held.listeners.add(fn); return () => { listeners.delete(fn); held.listeners.delete(fn); }; },
        release() { if (released) return; released = true; for (const fn of listeners) held.listeners.delete(fn); held.refs--; collect(held); },
      };
    },
    confirm(target) {
      const entry = entries.get(keyOf(target));
      if (!entry || disposed) return Promise.resolve(undefined);
      refresh(entry);
      if (!entry.state.confirmable) return Promise.resolve(locked(entry) ? commandOf(entry) : undefined);
      return deliver(entry, false);
    },
    retry(target) {
      const entry = entries.get(keyOf(target));
      if (!entry || disposed) return Promise.resolve(undefined);
      refresh(entry);
      if (!entry.state.ready || commandOf(entry)?.kind !== "uncertain") return Promise.resolve(undefined);
      return deliver(entry, true);
    },
    dispose() {
      if (disposed) return;
      disposed = true; stopCommands(); abort.abort();
      for (const entry of [...entries.values()]) { closeReads(entry); entry.listeners.clear(); }
      entries.clear();
    },
  };
}
