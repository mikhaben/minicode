import { createContext, useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { ClientProvider, useStoreSelector } from "@minicode/client/react";
import type { ClientOptions, IndexState, Lease, MachineAccess, ReadState, SessionRef, Store } from "@minicode/client";
import { DONE_HELD_MS, skillDocument, turnsOfSession, type AgentStatusFields, type SkillDocument, type Turn } from "@minicode/core";
import type { FallbackModel, HostSession, McpServers, PermissionsReport, Session, SkillList, TopicName, Topics } from "@minicode/protocol";
import { agentStatus, readAgentStatus, readFinish, restingFinish, sessionAgentStatus, type AgentStatusView, type ReadFields } from "./agentStatus";
import type { LiveMinibotSource } from "./live";
import type { HomeState } from "./home";
import { heldValue } from "./machineTools";
import { firstUnreadTurn } from "./lastRead";
import { sessionMascot, type Mascot } from "./subagents";
const Context = createContext<LiveMinibotSource | null>(null);
export function MinibotProvider({ source, children }: { source: LiveMinibotSource; children: ReactNode }) {
  return <Context.Provider value={source}><ClientProvider client={source.client}>{children}</ClientProvider></Context.Provider>;
}
export function useMinibotSource(): LiveMinibotSource {
  const source = useContext(Context);
  if (!source) throw new Error("MinibotProvider is required");
  return source;
}
export function useMachine() { return useStoreSelector(useMinibotSource().machine, value => value); }
const loading: ReadState<HomeState> = { kind: "loading" };
const idle: Store<ReadState<HomeState>> = { getSnapshot: () => loading, subscribe: () => () => {} };
const unsubscribed = () => () => {};
/** The chosen machine's home, held while mounted; `null` stays loading. */
export function useHome(environmentId: string | null): ReadState<HomeState> {
  const source = useMinibotSource();
  const [lease, setLease] = useState<{ source: LiveMinibotSource; environmentId: string; lease: Lease<ReadState<HomeState>> }>();
  useEffect(() => {
    if (environmentId === null) return;
    const held = source.home(environmentId);
    setLease({ source, environmentId, lease: held });
    return () => { held.release(); };
  }, [source, environmentId]);
  const alreadyHeld = useMemo<Store<ReadState<HomeState>>>(() => environmentId === null ? idle : { getSnapshot: () => source.heldHomeState(environmentId) ?? loading, subscribe: unsubscribed }, [source, environmentId]);
  const current = lease && lease.source === source && lease.environmentId === environmentId ? lease.lease : alreadyHeld;
  return useStoreSelector(current, value => value);
}
export { useStoreSelector };
const unknownHarness: Store<string | undefined> = { getSnapshot: () => undefined, subscribe: () => () => {} };

export function useHomeTools(environmentId: string | null) {
  const source = useMinibotSource(), home = heldValue(useHome(environmentId));
  const sessionId = home?.kind === "ready" ? home.home.sessionId : undefined;
  const [held, setHeld] = useState<{ source: LiveMinibotSource; environmentId: string; sessionId: string; lease: Lease<IndexState> }>();
  useEffect(() => {
    if (environmentId === null || sessionId === undefined) return;
    const lease = source.client.indexes.acquire(environmentId);
    setHeld({ source, environmentId, sessionId, lease });
    return () => lease.release();
  }, [source, environmentId, sessionId]);
  const current = held?.source === source && held.environmentId === environmentId && held.sessionId === sessionId ? held.lease : undefined;
  const store = useMemo<Store<string | undefined>>(() => current ? {
    subscribe: current.subscribe,
    getSnapshot: () => current.getSnapshot().rows.find(row => row.id === sessionId)?.harness,
  } : unknownHarness, [current, sessionId]);
  const harness = useStoreSelector(store, value => value);
  return { harness, cwd: home && "home" in home ? home.home?.cwd : undefined };
}

const noParents: Store<string> = { getSnapshot: () => "", subscribe: () => () => {} };
/**
 * The mascot each session of a machine wears (`sessionMascot`). The answer changes only when a parent link or the profile's
 * face does, so a list row's status alone re-renders no message that draws one.
 */
export function useMascots(environmentId: string): (sessionId: string) => Mascot | undefined {
  const source = useMinibotSource(), state = useHome(environmentId);
  const home = state.kind === "live" || state.kind === "stale" ? state.value : state.kind === "error" ? state.previous : undefined;
  const mainId = home?.kind === "ready" ? home.home.sessionId : undefined, shape = home?.profile.shape, color = home?.profile.color;
  const [links, setLinks] = useState<{ source: LiveMinibotSource; environmentId: string; store: Store<string> }>();
  useEffect(() => {
    const held = source.client.indexes.acquire(environmentId);
    const store: Store<string> = { subscribe: held.subscribe, getSnapshot: () => JSON.stringify(held.getSnapshot().rows.flatMap(row => row.parentSessionId ? [[row.id, row.parentSessionId]] : [])) };
    setLinks({ source, environmentId, store });
    return () => { held.release(); };
  }, [source, environmentId]);
  const parents = useStoreSelector(links && links.source === source && links.environmentId === environmentId ? links.store : noParents, value => value);
  return useMemo(() => {
    const parentOf = new Map<string, string>(parents ? JSON.parse(parents) as [string, string][] : []);
    return (sessionId: string) => sessionMascot(sessionId, id => parentOf.get(id), { sessionId: mainId, shape, color });
  }, [parents, mainId, shape, color]);
}
export function useLastRead({ target, value, turns, live, visible, reading, seesEnd, settled, place }: {
  target: SessionRef; value: HostSession | undefined; turns: readonly Turn[]; live: boolean; visible: boolean;
  reading: () => boolean; seesEnd: () => boolean; settled: () => boolean; place: (turnId: string) => void;
}): () => void {
  const source = useMinibotSource(), projectId = value?.projectId, { environmentId, sessionId } = target;
  const seen = useRef<number | null | undefined>(undefined);
  const last = turns[turns.length - 1], arrived = last && `${last.id}:${last.kind === "agent" ? last.state : ""}`;
  const showing = visible && !!value;
  const on = showing && live;
  const latest = useRef({ turns, seenAt: value?.seenAt, reading, seesEnd, settled, place, arrived, on, projectId });
  useLayoutEffect(() => { latest.current = { turns, seenAt: value?.seenAt, reading, seesEnd, settled, place, arrived, on, projectId }; });
  const marks = useRef<{ done?: string; sending?: string }>({});
  // A saved copy places the feed before the machine answers, then the machine's own copy places it again; only that one marks.
  useLayoutEffect(() => {
    if (!showing) return;
    const now = latest.current;
    if (now.reading()) return;
    const turn = firstUnreadTurn(now.turns, seen.current ?? now.seenAt);
    if (turn) now.place(turn.id);
  }, [showing, live]);
  const readEnd = useCallback(() => {
    const now = latest.current, arrival = now.arrived, project = now.projectId;
    if (!now.on || project === undefined || arrival === undefined) return;
    if (marks.current.done === arrival || marks.current.sending === arrival || !now.settled() || !now.seesEnd()) return;
    marks.current.sending = arrival;
    void source.markSeen(environmentId, project, sessionId).then(at => {
      if (marks.current.sending === arrival) marks.current.sending = undefined;
      if (at === undefined) return;
      marks.current.done = arrival;
      if (at > (seen.current ?? 0)) seen.current = at;
    });
  }, [source, environmentId, sessionId]);
  useEffect(() => { readEnd(); }, [readEnd, on, arrived, value]);
  return readEnd;
}

const statusLoading: ReadState<HostSession> = { kind: "loading" };
const statusMissing: ReadState<HostSession> = { kind: "missing" };
const waitingStatus: Store<ReadState<HostSession>> = { getSnapshot: () => statusLoading, subscribe: () => () => {} };
const noStatus: Store<ReadState<HostSession>> = { getSnapshot: () => statusMissing, subscribe: () => () => {} };

export type AgentStatusInput = {
  target: SessionRef | null;
  row: AgentStatusFields & ReadFields;
  form?: "words" | "mark";
  followed?: { source: LiveMinibotSource; target: SessionRef; read: ReadState<HostSession> };
};

type DoneHold = { session: string | null; working: boolean; observed?: string; expired: boolean };
export function useReadAgentStatus(view: AgentStatusView, row: ReadFields, target: SessionRef | null): AgentStatusView {
  const session = target && JSON.stringify([target.environmentId, target.sessionId]);
  const finish = restingFinish(view) ? row.latestTurn?.runId ?? "" : undefined, read = readFinish(view, row);
  const [hold, setHold] = useState<DoneHold>({ session, working: false, expired: false });
  let next = hold.session === session ? hold : { session, working: false, expired: false };
  if (finish === undefined && view.kind !== "quiet" && (!next.working || next.observed !== undefined)) next = { session, working: true, expired: false };
  if (finish !== undefined && next.observed !== finish && (!read || next.working)) next = { session, working: false, observed: finish, expired: false };
  if (next !== hold) setHold(next);
  const { observed, expired } = next;
  useEffect(() => {
    if (observed === undefined || expired) return;
    const timer = setTimeout(() => setHold(current => current.observed === observed ? { ...current, expired: true } : current), DONE_HELD_MS);
    return () => clearTimeout(timer);
  }, [session, observed, expired]);
  return read && observed !== undefined && !expired ? view : readAgentStatus(view, row);
}

/** Mounted live word surfaces hold transient chat feeds; marks and recorded receipts do not. */
export function useAgentStatus({ target, row, form = "words", followed }: AgentStatusInput): { view: AgentStatusView; read: ReadState<HostSession>; model?: string } {
  const source = useMinibotSource();
  const environmentId = target?.environmentId, sessionId = target?.sessionId;
  const fallback = agentStatus(row);
  const follows = form === "words" && !!target && (fallback.kind === "running" || fallback.kind === "background");
  const supplied = follows && followed?.source === source && followed.target.environmentId === environmentId && followed.target.sessionId === sessionId ? followed.read : undefined;
  const acquire = follows && supplied === undefined;
  const [held, setHeld] = useState<{ source: LiveMinibotSource; target: SessionRef; lease: Lease<ReadState<HostSession>>; released: boolean }>();
  useEffect(() => {
    if (!acquire || environmentId === undefined || sessionId === undefined) return;
    const ref = { environmentId, sessionId };
    const lease = source.client.sessions.acquire(ref, { view: "chat", retention: "transient" });
    const owner = { source, target: ref, lease, released: false };
    setHeld(owner);
    return () => { owner.released = true; lease.release(); };
  }, [source, environmentId, sessionId, acquire]);
  const current = acquire && held?.source === source && !held.released && held.target.environmentId === environmentId && held.target.sessionId === sessionId ? held.lease : acquire ? waitingStatus : noStatus;
  const own = useStoreSelector(current, value => value);
  const read = supplied ?? own;
  const turnsFor = useMemo(() => {
    let previous: readonly Turn[] | undefined;
    return (session: Session) => { previous = turnsOfSession(session, previous); return previous; };
  }, [source, environmentId, sessionId]);
  const value = follows && (read.kind === "live" || read.kind === "stale" ? read.value : read.kind === "error" ? read.previous : undefined);
  const followedView = value && value.session.id === sessionId ? sessionAgentStatus(row, value.session, turnsFor(value.session)) : fallback;
  const view = useReadAgentStatus(followedView, row, target);
  return { view: read.kind === "stale" || read.kind === "error" ? { ...view, work: { ...view.work, live: false, wave: false } } : view, read, ...(value && value.session.id === sessionId && value.session.model ? { model: value.session.model } : {}) };
}
/**
 * Engine's Backup models list (backend model-fallback plan D400): the machine's `saved` list, or the one a save just sent
 * until the machine's settings answer with a new list; `busy` while that save runs. A refused save goes back to `saved`
 * and leaves its message in `error`.
 */
export function useBackupModels(saved: FallbackModel[], write: (next: FallbackModel[]) => Promise<unknown>) {
  const [pending, setPending] = useState<{ base: FallbackModel[]; next: FallbackModel[] }>();
  const [busy, setBusy] = useState(false), [error, setError] = useState<string>();
  const list = pending && pending.base === saved ? pending.next : saved;
  function save(next: FallbackModel[]) {
    setPending({ base: saved, next }); setBusy(true); setError(undefined);
    write(next).catch((failure: unknown) => { setPending(undefined); setError(failure instanceof Error ? failure.message : String(failure)); }).finally(() => setBusy(false));
  }
  return { list, busy, error, save };
}

type Held<T> = { machines: MachineAccess | undefined; scope: string; read: ReadState<T> };
const LOADING = { kind: "loading" } as const;
const UNAVAILABLE = "Machine connections are unavailable here";
const message = (error: unknown) => error instanceof Error ? error.message : String(error);

function useTopicRead<K extends TopicName>(machines: MachineAccess | undefined, environmentId: string | null, scope: string | null, topic: K, params: Topics[K]["params"], label: string): [ReadState<Topics[K]["snapshot"]>, () => void] {
  const latest = useRef(params);
  latest.current = params;
  const [held, setHeld] = useState<Held<Topics[K]["snapshot"]>>(), [attempt, setAttempt] = useState(0);
  const retry = useCallback(() => setAttempt(value => value + 1), []);
  useEffect(() => {
    if (scope === null || environmentId === null) return;
    let active = true;
    const publish = (next: (read: ReadState<Topics[K]["snapshot"]>) => ReadState<Topics[K]["snapshot"]>) => {
      if (active) setHeld(current => ({ machines, scope, read: next(current && current.machines === machines && current.scope === scope ? current.read : LOADING) }));
    };
    const value = (value: Topics[K]["snapshot"]) => publish(() => ({ kind: "live", value }));
    const fail = (text: string) => publish(read => { const previous = heldValue(read); return { kind: "error", message: text, ...(previous === undefined ? {} : { previous }) }; });
    if (!machines) { fail(UNAVAILABLE); return () => { active = false; }; }
    const subscription = machines.subscribe(topic, latest.current, { snapshot: value, event: value, error: (wire: { message: string }) => fail(wire.message),
      end: (reason: string) => { if (reason !== "unsubscribed" && reason !== "environment_offline") fail(`${label} unavailable (${reason})`); } } as never, environmentId);
    return () => { active = false; subscription.close(); };
  }, [machines, environmentId, scope, topic, label, attempt]);
  return [held && held.machines === machines && held.scope === scope ? held.read : LOADING, retry];
}

const noMachine = () => () => {};

export function useMachineOnline(machines: MachineAccess | undefined, environmentId: string | null): boolean {
  const subscribe = useCallback((fn: () => void) => machines && environmentId ? machines.subscribeStatus(environmentId, () => fn()) : noMachine(), [machines, environmentId]);
  return useSyncExternalStore(subscribe, () => !!machines && !!environmentId && machines.status(environmentId).kind === "open");
}

export function usePermissionsReport(machines: MachineAccess | undefined, environmentId: string | null, onReturn?: (read: () => void) => () => void): ReadState<PermissionsReport> {
  const [read, retry] = useTopicRead(machines, environmentId, environmentId, "backend.permissions", {}, "Permissions");
  useEffect(() => onReturn?.(retry), [onReturn, retry]);
  return read;
}

export type ConnectorsRead = { read: ReadState<McpServers>; online: boolean; retry(): void; refresh(): void; refreshing: boolean; refreshError?: string };

export function useConnectors(machines: MachineAccess | undefined, call: ClientOptions["host"]["call"] | undefined, environmentId: string | null, cwd: string | undefined): ConnectorsRead {
  const scope = environmentId === null || cwd === undefined ? null : JSON.stringify([environmentId, cwd]);
  const [refreshed, setRefreshed] = useState<{ scope: string; pending: boolean; error?: string }>();
  const online = useMachineOnline(machines, environmentId);
  const [read, retry] = useTopicRead(machines, environmentId, scope, "mcp", { cwd: cwd! }, "MCP servers");
  const current = refreshed?.scope === scope ? refreshed : undefined;
  function refresh() {
    if (!scope || !call || !online || current?.pending) return;
    const captured = scope, settle = (error?: string) => setRefreshed(value => value?.scope === captured ? { scope: captured, pending: false, ...(error === undefined ? {} : { error }) } : value);
    setRefreshed({ scope: captured, pending: true });
    if (read.kind === "error") retry();
    call("mcp.refresh", { cwd: cwd! }, { env: environmentId! }).then(() => settle(), failure => settle(message(failure)));
  }
  return { read, online, retry, refresh, refreshing: !!current?.pending, ...(current?.error === undefined ? {} : { refreshError: current.error }) };
}

export function useSkills(machines: MachineAccess | undefined, environmentId: string | null): { read: ReadState<SkillList>; online: boolean; retry(): void } {
  const online = useMachineOnline(machines, environmentId);
  const [read, retry] = useTopicRead(machines, environmentId, environmentId, "skills", {}, "Skills");
  return { read, online, retry };
}

export function useSkillFile(call: ClientOptions["host"]["call"], environmentId: string, path: string): { read: ReadState<SkillDocument>; retry(): void } {
  const [held, setHeld] = useState<{ key: string; read: ReadState<SkillDocument> }>(), [attempt, setAttempt] = useState(0);
  const retry = useCallback(() => setAttempt(value => value + 1), []);
  const key = JSON.stringify([environmentId, path]);
  useEffect(() => {
    const abort = new AbortController();
    const settle = (next: (read: ReadState<SkillDocument>) => ReadState<SkillDocument>) => {
      if (!abort.signal.aborted) setHeld(current => ({ key, read: next(current?.key === key ? current.read : LOADING) }));
    };
    call("files.readText", { path }, { env: environmentId, signal: abort.signal }).then(
      file => settle(() => ({ kind: "live", value: skillDocument(file.content) })),
      failure => settle(read => ({ kind: "error", message: message(failure), ...(heldValue(read) ? { previous: heldValue(read) } : {}) })),
    );
    return () => abort.abort();
  }, [call, environmentId, path, key, attempt]);
  return { read: held?.key === key ? held.read : LOADING, retry };
}

const ARCHIVE_AFTER = "sessions.autoArchiveDays.minibot";
type ArchiveChange = { scope: string; next: number | null; busy: boolean; answeredOver?: Topics["settings"]["snapshot"]; error?: string };
export type ArchiveAfter = {
  kind: ReadState<unknown>["kind"];
  note?: string;
  value: number | null | undefined;
  online: boolean;
  saving: boolean;
  error?: string;
  retry(): void;
  save(days: number | null): void;
};

export function useArchiveAfter(machines: MachineAccess | undefined, call: ClientOptions["host"]["call"] | undefined, environmentId: string | null, name: string): ArchiveAfter {
  const [change, setChange] = useState<ArchiveChange>();
  const online = useMachineOnline(machines, environmentId);
  const [settings, retry] = useTopicRead(machines, environmentId, environmentId, "settings", {}, "Settings");
  const snapshot = heldValue(settings), latest = useRef(snapshot);
  latest.current = snapshot;
  const stored = snapshot?.settings[ARCHIVE_AFTER], current = change && change.scope === environmentId ? change : undefined;
  const sending = current && current.error === undefined && (current.busy || current.answeredOver === snapshot);
  function save(days: number | null) {
    if (environmentId === null || !call || !online || current?.busy || stored === undefined || days === stored) return;
    const scope = environmentId;
    setChange({ scope, next: days, busy: true });
    const settle = (error?: string) => setChange(value => value?.scope === scope && value.next === days ? { ...value, busy: false, answeredOver: latest.current, ...(error === undefined ? {} : { error }) } : value);
    call("settings.set", { key: ARCHIVE_AFTER, value: days }, { env: scope }).then(() => settle(), failure => settle(message(failure)));
  }
  const kind = stored === undefined && (settings.kind === "live" || settings.kind === "stale") ? "missing" : settings.kind, saving = !!current?.busy;
  const note = saving ? "Saving…" : settings.kind === "error" ? settings.message : kind === "missing" ? `${name} doesn’t report this setting` : !online ? `${name} is offline` : kind === "loading" ? "Loading…" : undefined;
  return { kind, note, value: sending ? current.next : stored, online, saving, ...(current?.error === undefined ? {} : { error: current.error }), retry, save };
}
