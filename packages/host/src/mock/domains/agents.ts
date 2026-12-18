import type { ActiveSessions, HostSessionSummary, LastUserChange, Session, WatchedRow, WatchedSession, WatchedSessions } from "@minicode/protocol";
import { changes, watched } from "../fixtures/agents/sessions";
import type { MockContext, MockDomain, TopicSink } from "../state";
import { getSession, saveSession } from "../turns";
import { sessionSummary } from "./sessions";

/** An `agents.watching` subscription and the list it last sent. */
type WatchSubscriber = { sessionId: string; sink: TopicSink<"agents.watching">; sent: string; version: number };
/** An `agents.active` subscription and the rows it last sent, without their revisions. */
type ActiveSubscriber = { sink: TopicSink<"agents.active">; sent: string; version: number };
declare module "../state" {
  interface MockSlices { agents: { watched: Map<string, WatchedSession[]>; changes: Map<string, LastUserChange>; baselines: Map<string, Pick<Session, "harness" | "model" | "modelSettings" | "runtimeMode">>; subscribers: Set<WatchSubscriber>; active: Set<ActiveSubscriber> } }
}

/** BE protocol agent.rs `WatchedRow::from`: the summary fields a row shows. */
function watchedRow(summary: HostSessionSummary): WatchedRow {
  const { projectId, title, harness, status, needsInput, attention, createdAt, parentSessionId, attributes, latestTurn, backgroundTasks, backgroundAgents, modelSettings, sending, archived, archivedAt, archivedBy, lastUserChange } = summary;
  return { projectId, title, harness, status, needsInput: !!needsInput, createdAt, ...(attention ? { attention } : {}), ...(parentSessionId ? { parentSessionId } : {}),
    ...(attributes ? { attributes } : {}), ...(latestTurn ? { latestTurn } : {}), ...(backgroundTasks ? { backgroundTasks } : {}), ...(backgroundAgents ? { backgroundAgents } : {}),
    ...(modelSettings ? { modelSettings } : {}), ...(sending ? { sending } : {}), ...(archived ? { archived, archivedAt, ...(archivedBy ? { archivedBy } : {}) } : {}), ...(lastUserChange ? { lastUserChange } : {}) };
}

/**
 * Whether an attached session below `sessionId`, at any depth, ended its latest turn failed and
 * isn't working or archived (BE store.rs `failed_turns`); `sessionId`'s own state never counts.
 */
function descendantFailed(summaries: ReadonlyMap<string, HostSessionSummary>, sessionId: string): boolean {
  const below = [...summaries.values()].filter((summary) => summary.parentSessionId === sessionId);
  return below.some((summary) => (!summary.archived && summary.latestTurn?.state === "failed" && summary.status !== "running" && !(summary.backgroundTasks ?? 0))
    || descendantFailed(summaries, summary.id));
}

/** A watch entry's row: what its session's row shows, and whether something failed below it. */
function entryRow(summaries: ReadonlyMap<string, HostSessionSummary>, summary: HostSessionSummary): WatchedRow {
  return { ...watchedRow(summary), ...(descendantFailed(summaries, summary.id) ? { descendantFailed: true } : {}) };
}

/**
 * BE agents/src/active.rs: every attached session that runs, has background tasks or waits on
 * the user, and its attached ancestors, oldest first; roots stay out.
 */
function activeSessions(ctx: MockContext): ActiveSessions {
  const summaries = new Map([...ctx.slice("sessions").values()].map((value) => [value.session.id, sessionSummary(value, ctx)]));
  const members = new Map<string, HostSessionSummary>();
  for (const summary of summaries.values()) {
    if (!summary.parentSessionId || !(summary.status === "running" || (summary.backgroundTasks ?? 0) > 0 || summary.needsInput || summary.sending)) continue;
    for (let at: HostSessionSummary | undefined = summary; at?.parentSessionId && !members.has(at.id); at = summaries.get(at.parentSessionId)) members.set(at.id, at);
  }
  return { sessions: [...members.values()].sort((a, b) => a.createdAt - b.createdAt || a.id.localeCompare(b.id))
    .map((summary) => ({ id: summary.id, revision: summary.revision, row: entryRow(summaries, summary) })) };
}
const shownActive = (list: ActiveSessions) => JSON.stringify(list.sessions.map(({ id, row }) => [id, row]));

/**
 * The sessions `sessionId` started or watches (BE agents/src/watching.rs): its children first in
 * the order they were started, then the sessions it watches. An archived one stays out, and an
 * unknown session lists none.
 */
function watching(ctx: MockContext, sessionId: string): WatchedSessions {
  const sessions = ctx.slice("sessions");
  const summaries = new Map([...sessions.values()].map((value) => [value.session.id, sessionSummary(value, ctx)]));
  const children = [...sessions.values()].filter((value) => value.session.parentSessionId === sessionId && !value.archived)
    .sort((a, b) => a.createdAt - b.createdAt || a.session.id.localeCompare(b.session.id))
    .map((value): WatchedSession => ({ sessionId: value.session.id, relation: "child", reports: true, row: entryRow(summaries, summaries.get(value.session.id)!) }));
  const others = sessions.has(sessionId) ? (ctx.slice("agents").watched.get(sessionId) ?? []).flatMap((entry): WatchedSession[] => {
    const summary = summaries.get(entry.sessionId);
    return summary ? summary.archived ? [] : [{ ...entry, row: entryRow(summaries, summary) }] : entry.tombstone ? [entry] : [];
  }) : [];
  const deletedChildren = others.filter(entry => entry.relation === "child");
  return { sessions: [...children, ...deletedChildren].sort((a, b) => (a.row?.createdAt ?? a.tombstone?.createdAt ?? Infinity) - (b.row?.createdAt ?? b.tombstone?.createdAt ?? Infinity))
    .concat(others.filter(entry => entry.relation !== "child")) };
}

/**
 * Sends each open `agents.watching` and `agents.active` subscription its list again when what it
 * shows changed; a save that changes only a revision or a clock sends nothing.
 */
export function refreshWatching(ctx: MockContext): void {
  const { subscribers, active } = ctx.slice("agents");
  for (const subscriber of subscribers) {
    const list = watching(ctx, subscriber.sessionId), json = JSON.stringify(list);
    if (json === subscriber.sent) continue;
    subscriber.sent = json;
    subscriber.sink.event(list, String(++subscriber.version));
  }
  if (!active.size) return;
  const list = activeSessions(ctx), json = shownActive(list);
  for (const subscriber of active) {
    if (json === subscriber.sent) continue;
    subscriber.sent = json;
    subscriber.sink.event(list, String(++subscriber.version));
  }
}

export const agentsDomain = {
  createSlice: (scenario, _workspace, world) => ({ agents: {
    watched: scenario === "agents" && !world?.remote ? structuredClone(watched) : new Map<string, WatchedSession[]>(),
    changes: scenario === "agents" && !world?.remote ? structuredClone(changes) : new Map<string, LastUserChange>(),
    baselines: new Map<string, Pick<Session, "harness" | "model" | "modelSettings" | "runtimeMode">>(),
    subscribers: new Set<WatchSubscriber>(),
    active: new Set<ActiveSubscriber>(),
  } }),
  methods: {
    "sessions.setAgentMode": (ctx, { sessionId, mode }, { commandId }) => {
      if (mode !== "operator" && mode !== "orchestrate" && mode !== "off") ctx.fail("bad_request", "invalid_params", `Unknown agent mode ${mode}`);
      const session = getSession(ctx, sessionId);
      // BE sessions/src/decide.rs apply_agent_mode: a child takes no access but the one its parent gave it.
      if (mode !== "off" && session.session.parentSessionId) ctx.fail("bad_request", "attached_session", "A session another session started takes no agent access of its own");
      session.agentMode = mode;
      saveSession(ctx, session);
      return { commandId: commandId!, sessionId, revision: session.revision, agentMode: mode };
    },
  },
  topics: {
    "agents.watching": (ctx, { sessionId }, sink) => {
      const list = watching(ctx, sessionId);
      const subscriber: WatchSubscriber = { sessionId, sink, sent: JSON.stringify(list), version: 0 };
      sink.snapshot(list, "0");
      ctx.slice("agents").subscribers.add(subscriber);
      return { close() { ctx.slice("agents").subscribers.delete(subscriber); } };
    },
    "agents.active": (ctx, _params, sink) => {
      const list = activeSessions(ctx);
      const subscriber: ActiveSubscriber = { sink, sent: shownActive(list), version: 0 };
      sink.snapshot(list, "0");
      ctx.slice("agents").active.add(subscriber);
      return { close() { ctx.slice("agents").active.delete(subscriber); } };
    },
  },
} satisfies MockDomain;
