import { applySessionListEvent, sessionMascot, type SessionRow } from "@minicode/core";
import type { SubscribePriority, Subscription } from "@minicode/host";
import type { HostSessionSummary, SessionsListEvent, SessionsListParams } from "@minicode/protocol";
import { saveList } from "./caches";
import type { Client, ClientOptions, ListFailure, Managed, ProjectAcquireOptions, ProjectRows } from "./types";

/**
 * A project's rows: the daemon's `sessions.list` summaries, each with the app's pin from the
 * project's `pins` topic and its mascot. `summaries` and `pinned` are what the two topics last said.
 */
type Entry = {
  environmentId: string; projectId: string; state: ProjectRows; waiting: boolean; refs: number;
  summaries: readonly HostSessionSummary[]; pinned: ReadonlySet<string>; pinsDigest?: string; cursor?: string; build?: string; pinsError?: ListFailure;
  priority: SubscribePriority; rank?: () => number;
  listeners: Set<() => void>; subscription?: Subscription; pins?: Subscription; stop?: () => void; cancel?: () => void; generation: number;
};
const LIST_RANK_BASE = 1e14;
function maxUpdatedAt(summaries: readonly HostSessionSummary[]): number {
  let max = 0;
  for (const summary of summaries) if (summary.updatedAt > max) max = summary.updatedAt;
  return max;
}
function clampRank(value: number): number {
  return Number.isFinite(value) ? Math.min(Math.max(0, value), LIST_RANK_BASE - 1) : 0;
}
function projectRank(entry: Entry): number {
  return Math.max(entry.rank?.() ?? 0, maxUpdatedAt(entry.summaries));
}
/** Each summary's row, kept per summary object and pin so an unchanged row stays the same object. */
const decorated = new WeakMap<HostSessionSummary, { pinned: boolean; row: SessionRow }>();
function rowsOf(summaries: readonly HostSessionSummary[], pinned: ReadonlySet<string>, previous: readonly SessionRow[]): readonly SessionRow[] {
  const next = summaries.map((summary): SessionRow => {
    const pin = pinned.has(summary.id), mascot = sessionMascot(summary);
    if (!pin && mascot === undefined) return summary;
    const held = decorated.get(summary);
    if (held?.pinned === pin) return held.row;
    const row = { ...summary, ...(pin ? { pinned: true } : {}), ...(mascot === undefined ? {} : { mascot }) };
    decorated.set(summary, { pinned: pin, row });
    return row;
  });
  return next.length === previous.length && next.every((row, index) => row === previous[index]) ? previous : next;
}
export function createProjectStreams(options: ClientOptions): Managed<Client["projects"]> {
  const entries = new Map<string, Entry>();
  let disposed = false;
  const keyOf = (env: string, project: string) => JSON.stringify([env, project]);
  const current = (entry: Entry) => !disposed && entries.get(keyOf(entry.environmentId, entry.projectId)) === entry;
  const publish = (entry: Entry, state: ProjectRows) => {
    if (entry.state.rows === state.rows && entry.state.fresh === state.fresh && entry.state.error === state.error) return;
    entry.state = state;
    entry.cancel?.();
    entry.cancel = options.notify(() => { for (const listener of [...entry.listeners]) listener(); });
  };
  const save = (entry: Entry) => saveList(options.listCache, entry.environmentId, entry.projectId, {
    summaries: entry.summaries,
    ...(entry.cursor === undefined ? {} : { cursor: entry.cursor }),
    pinned: [...entry.pinned],
    ...(entry.pinsDigest === undefined ? {} : { pinsDigest: entry.pinsDigest }),
    ...(entry.build === undefined ? {} : { build: entry.build }),
  });
  const publishRows = (entry: Entry, state: Omit<ProjectRows, "rows">) =>
    publish(entry, { ...state, rows: rowsOf(entry.summaries, entry.pinned, entry.state.rows), ...(entry.pinsError && !state.error ? { error: entry.pinsError } : {}) });
  function listenPins(entry: Entry) {
    const generation = entry.generation;
    let ended = false;
    const live = () => current(entry) && entry.generation === generation;
    const receive = (value: { sessionIds: string[] }, _cursor?: string, digest?: string) => {
      if (!live()) return;
      entry.pinsError = undefined;
      entry.pinned = new Set(value.sessionIds);
      entry.pinsDigest = digest;
      publishRows(entry, { fresh: entry.state.fresh, ...(entry.state.error?.list === "sessions" && { error: entry.state.error }) });
      if (!entry.waiting) save(entry);
    };
    const subscription = options.machines.subscribe("pins", { projectId: entry.projectId }, {
      snapshot: receive, event: receive,
      unchanged(cursor, digest) {
        if (!live()) return;
        if (entry.pinsDigest !== digest) {
          entry.pinsDigest = undefined;
          subscription.restart();
          return;
        }
        receive({ sessionIds: [...entry.pinned] }, cursor, digest);
      },
      end(reason) {
        if (!live() || reason === "unsubscribed") return;
        if (reason === "environment_offline") return;
        ended = true; entry.pins = undefined;
        entry.pinsError = { list: "pins", reason };
        publishRows(entry, { fresh: entry.state.fresh });
      },
    }, entry.environmentId, {
      first: entry.priority <= 1,
      priority: entry.priority,
      rank: () => clampRank(projectRank(entry)),
      have: entry.pinsDigest ?? "",
    });
    if (!live() || ended) subscription.close(); else entry.pins = subscription;
  }
  const servedBuild = (entry: Entry) => { const status = options.machines.status(entry.environmentId); return status.kind === "open" ? status.welcome.build : undefined; };
  const served = (entry: Entry) => { entry.build = servedBuild(entry) ?? entry.build; };
  const openParams = (entry: Entry): SessionsListParams => {
    const build = servedBuild(entry);
    const known = build !== undefined && build === entry.build ? entry.summaries.map(({ id, revision }) => ({ id, revision })) : undefined;
    return { projectId: entry.projectId, acceptUnchanged: true, ...(known ? { known } : {}) };
  };
  const applied = (rows: readonly HostSessionSummary[], events: readonly SessionsListEvent[]) => events.reduce((held, event) => {
    const result = applySessionListEvent(held, event);
    return result.kind === "apply" ? result.rows : held;
  }, rows as HostSessionSummary[]);
  function listen(entry: Entry, cursor?: string) {
    const generation = ++entry.generation;
    let refusal: string | undefined, ended = false;
    const live = () => current(entry) && entry.generation === generation;
    const stale = () => {
      entry.waiting = true;
      publish(entry, { ...entry.state, fresh: false });
      entry.subscription?.restart();
    };
    entry.waiting = true;
    const subscription = options.machines.subscribe("sessions.list", { projectId: entry.projectId, acceptUnchanged: true }, {
      snapshot(value, next) {
        if (!live()) return;
        const listed = Array.isArray(value);
        if (listed) {
          const held = entry.summaries;
          const known = new Map(held.map(row => [row.id, row]));
          const next = value.map(row => {
            const previous = known.get(row.id);
            return previous?.revision === row.revision
              && previous.scheduledResumeAt === row.scheduledResumeAt
              && previous.openAsk?.kind === row.openAsk?.kind
              && previous.openAsk?.title === row.openAsk?.title
              ? previous : row;
          });
          entry.summaries = next.length === held.length && next.every((row, index) => row === held[index]) ? held : next;
        } else if (value.kind === "changed") {
          entry.summaries = applied(entry.summaries, [...value.sessions.map(session => ({ kind: "upsert" as const, session })), ...value.removed.map(sessionId => ({ kind: "remove" as const, sessionId }))]);
        } else if (value.kind !== "unchanged") { stale(); return; }
        served(entry);
        entry.waiting = false; refusal = undefined; entry.cursor = next;
        publishRows(entry, { fresh: true });
        save(entry);
      },
      event(value, next) {
        if (!live()) return;
        if (value.kind !== "upsert" && value.kind !== "remove") { stale(); return; }
        if (entry.waiting) return;
        const result = applySessionListEvent(entry.summaries as HostSessionSummary[], value);
        if (result.kind === "resubscribe") { stale(); return; }
        entry.summaries = result.rows; entry.cursor = next;
        served(entry);
        publishRows(entry, { fresh: true });
        save(entry);
      },
      error(error) { if (live()) refusal = error.message; },
      end(reason) {
        if (!live() || reason === "unsubscribed") return;
        entry.waiting = true;
        if (reason === "environment_offline") { publishRows(entry, { fresh: false }); return; }
        ended = true; entry.subscription = undefined;
        publish(entry, { ...entry.state, fresh: false, error: { list: "sessions", reason, ...(refusal === undefined ? {} : { message: refusal }) } });
      },
    }, entry.environmentId, {
      first: entry.priority <= 1,
      priority: entry.priority,
      rank: () => LIST_RANK_BASE + clampRank(projectRank(entry)),
      paramsOnOpen: () => openParams(entry),
      ...(cursor === undefined ? {} : { cursor }),
    });
    if (!live() || ended) { subscription.close(); return; }
    entry.subscription = subscription;
    entry.pins?.close(); entry.pins = undefined;
    listenPins(entry);
  }
  const close = (entry: Entry) => { entry.generation++; entry.subscription?.close(); entry.pins?.close(); entry.stop?.(); entry.cancel?.(); entry.listeners.clear(); };
  return {
    acquire(environmentId, projectId, acquireOptions?: ProjectAcquireOptions) {
      if (disposed) throw new Error("Client source is disposed");
      const key = keyOf(environmentId, projectId);
      let entry = entries.get(key);
      if (!entry) {
        const savedLists = options.listCache?.read(environmentId), saved = savedLists?.lists[projectId];
        const summaries = saved?.summaries ?? [], pinned = new Set(saved?.pinned);
        entry = {
          environmentId, projectId, state: { rows: rowsOf(summaries, pinned, []), fresh: false }, summaries, pinned, waiting: true, refs: 0, generation: 0, listeners: new Set(),
          priority: acquireOptions?.priority ?? 1,
          ...(acquireOptions?.rank ? { rank: acquireOptions.rank } : {}),
          ...(saved?.pinsDigest === undefined ? {} : { pinsDigest: saved.pinsDigest }),
          ...(saved?.cursor === undefined ? {} : { cursor: saved.cursor }), ...(saved?.build === undefined ? {} : { build: saved.build }),
        };
        entries.set(key, entry);
        const created = entry;
        created.stop = options.machines.subscribeStatus(environmentId, status => {
          if (current(created) && status.kind !== "open") { created.waiting = true; publish(created, { ...created.state, fresh: false }); }
        });
        listen(created, created.cursor);
      } else {
        if (acquireOptions?.rank) entry.rank = acquireOptions.rank;
        if (acquireOptions?.priority !== undefined) entry.priority = acquireOptions.priority;
        if (!entry.subscription) listen(entry);
        else if (!entry.pins) listenPins(entry);
      }
      const held = entry;
      held.refs++;
      let released = false;
      const listeners = new Set<() => void>();
      return {
        getSnapshot: () => held.state,
        subscribe(fn) { if (released) return () => {}; listeners.add(fn); held.listeners.add(fn); return () => { listeners.delete(fn); held.listeners.delete(fn); }; },
        release() {
          if (released) return;
          released = true;
          for (const listener of listeners) held.listeners.delete(listener);
          if (--held.refs || !current(held)) return;
          entries.delete(key); close(held);
        },
      };
    },
    forgetMachine(environmentId) { for (const [key, entry] of entries) if (entry.environmentId === environmentId) { entries.delete(key); close(entry); } },
    dispose() { if (disposed) return; disposed = true; for (const entry of entries.values()) close(entry); entries.clear(); },
  };
}
