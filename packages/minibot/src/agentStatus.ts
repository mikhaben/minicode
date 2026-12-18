import {
  agentLiveStatus, backgroundWorkOf, isSending, isUnseen, nativeAgentStatus, reportStatus, turnsOfSession, turnStatus,
  type AgentLiveStatus, type AgentRowOutcome, type AgentRowStatus, type AgentStatusFields, type AgentTurnView,
  type BuiltinRun, type FollowedAgentStatus, type Turn, type WorkStatus, type ActivityStep, type callState,
} from "@minicode/core";
import type { AgentMessage, HostSession, HostSessionSummary, Session } from "@minicode/protocol";

export type AgentTone = "run" | "background" | "need" | "done" | "failed" | "stopped" | "quiet";
export type AgentStatusView = {
  kind: "running" | "sending" | "background" | "waiting" | "ended" | "quiet";
  work: WorkStatus;
  tone: AgentTone;
  outcome?: AgentRowOutcome;
  tag?: string;
};

export function toolAgentStatus(state: ReturnType<typeof callState>, step: Pick<ActivityStep, "id" | "status">): AgentStatusView {
  const live = state === "pending";
  const tone = state === "rejected" ? "failed" : live ? "run" : "done";
  return { kind: live ? "background" : "ended", tone,
    work: { key: `${step.id}:${state}`, label: step.status, live, wave: live },
    ...(live ? {} : { outcome: tone === "failed" ? "failed" : "done" }),
  };
}

export function agentTone(state: AgentRowStatus): AgentTone {
  switch (state.kind) {
    case "running": case "sending": return "run";
    case "background": return "background";
    case "waiting": return "need";
    case "ended": return state.outcome === "failed" ? "failed" : state.outcome === "stopped" ? "stopped" : state.outcome === "done" || state.outcome === "answered" ? "done" : "quiet";
    case "sub": return state.waiting ? "need" : "quiet";
    case "none": return "quiet";
  }
}

function rowView({ state, work }: AgentLiveStatus): AgentStatusView {
  return {
    kind: state.kind === "none" || state.kind === "sub" ? "quiet" : state.kind,
    work: state.kind === "none" ? { ...work, label: "Idle" } : work,
    tone: agentTone(state),
    ...(state.kind === "ended" ? { outcome: state.outcome } : {}),
    ...((state.kind === "running" || state.kind === "background") && state.tag ? { tag: state.tag } : {}),
  };
}

/** Session-list words, including the starting fallback before a demanded feed arrives. */
export function agentStatus(row: AgentStatusFields, followed?: FollowedAgentStatus): AgentStatusView {
  return rowView(agentLiveStatus(row, followed));
}

/** The watched row owns state even if the session feed still contains its previous settled turn. */
export function sessionAgentStatus(row: AgentStatusFields, session: Session, turns: readonly Turn[] = turnsOfSession(session)): AgentStatusView {
  let turn: AgentTurnView | undefined;
  for (let index = turns.length - 1; index >= 0; index--) {
    const item = turns[index]!;
    if (item.kind === "agent" && !item.compact) { turn = item; break; }
  }
  const work = turn && turnStatus({ ...turn, state: "running" });
  return agentStatus(row, {
    ...(work ? { turn: { ...work, key: work.live ? work.label : work.key } } : {}),
    background: backgroundWorkOf(session),
  });
}

/**
 * A conversation header's status: its agent's own step while its turn runs or waits on background work, otherwise the list
 * row's short words ("Answered you", "Failed"), with the open copy winning over the index row. A finished turn's work summary
 * stays in the feed.
 */
export function conversationStatus(row: HostSessionSummary | undefined, value?: HostSession, turns: readonly Turn[] = value ? turnsOfSession(value.session) : []): AgentStatusView {
  const sending = !!row?.sending || (!!value && isSending(value.session));
  const current = [...turns].reverse().find(turn => turn.kind === "agent" && !turn.compact);
  return current?.kind === "agent" && !value?.archived && (value?.session.busy || (!sending && current.background))
    ? turnAgentStatus(current)
    : agentStatus({ ...row, ...(value ? { status: value.status, sending, backgroundTasks: value.session.backgroundTasks?.length, backgroundAgents: value.session.backgroundAgents, ...(value.archived ? { archived: true, archivedBy: value.archivedBy } : {}) } : {}) });
}

export type ReadFields = Partial<Pick<HostSessionSummary, "status" | "needsInput" | "latestTurn" | "updatedAt" | "seenAt" | "backgroundTasks" | "backgroundAgents" | "sending">>;
const RESTING_OUTCOMES: ReadonlySet<AgentRowOutcome> = new Set(["done", "answered", "stopped"]);
const RESTED: AgentStatusView = { kind: "quiet", work: { key: "idle", label: "Idle", live: false, wave: false }, tone: "quiet" };

export function restingFinish(view: AgentStatusView): boolean {
  return view.kind === "ended" && !!view.outcome && RESTING_OUTCOMES.has(view.outcome);
}

export function readFinish(view: AgentStatusView, row: ReadFields): boolean {
  return restingFinish(view)
    && !isUnseen({ ...row, status: row.status ?? "idle", updatedAt: row.updatedAt ?? 0, seenAt: row.seenAt ?? null });
}

export function readAgentStatus(view: AgentStatusView, row: ReadFields): AgentStatusView {
  return readFinish(view, row) ? RESTED : view;
}

export function sessionReadFields(row: ReadFields | undefined, value?: Pick<HostSession, "updatedAt" | "seenAt">): ReadFields {
  if (!value) return row ?? {};
  return { ...row, updatedAt: Math.max(row?.updatedAt ?? 0, value.updatedAt), seenAt: Math.max(row?.seenAt ?? 0, value.seenAt ?? 0) || null };
}

/** A turn's status from its blocks; a running turn's live step, a finished one's work summary. */
export function turnAgentStatus(turn: AgentTurnView): AgentStatusView {
  const work = turnStatus(turn);
  const waiting = turn.state === "running" && !!turn.requestOpen;
  const tone: AgentTone = waiting ? "need" : turn.state === "failed" ? "failed" : turn.state === "stopped" ? "stopped"
    : turn.state === "running" ? "run" : turn.background ? "background" : "done";
  return {
    kind: waiting ? "waiting" : turn.state === "running" ? "running" : turn.background ? "background" : "ended",
    work, tone,
    ...(turn.state === "failed" ? { outcome: "failed" as const } : turn.state === "stopped" ? { outcome: "stopped" as const } : turn.state === "done" && !turn.background ? { outcome: "done" as const } : {}),
  };
}

/** Native execution and interaction authority is already reflected in the core run's words. */
export function builtinAgentStatus(run: BuiltinRun): AgentStatusView {
  const native = run.native && nativeAgentStatus(run.native);
  if (native?.kind === "unknown" || native?.kind === "unavailable") return { kind: "quiet", work: run.status, tone: "quiet" };
  if (native?.kind === "waiting") return { kind: "waiting", work: run.status, tone: "need" };
  if (run.state === "working") return { kind: "running", work: run.status, tone: "run", ...(run.tag ? { tag: run.tag } : {}) };
  const outcome = run.state;
  return { kind: "ended", work: { ...run.status, key: outcome }, tone: outcome, outcome };
}

/** Recorded reports never follow their sender or animate as current work. */
export function reportAgentStatus(messages: readonly AgentMessage[]): AgentStatusView {
  const statuses = messages.map(message => reportStatus(message) ?? (message.kind === "notice" && message.status === "stopped" ? reportStatus({ ...message, kind: "outcome" }) : undefined));
  const label = statuses.flatMap(status => status ? [status.label] : []).join(" · ") || "Report";
  const need = messages.some(message => message.kind === "attention");
  const failed = statuses.some(status => status?.failed);
  const done = messages.some(message => message.kind === "outcome" && message.status === "settled" && message.origin?.kind !== "user");
  const stopped = messages.some(message => message.status === "stopped" || message.status === "interrupted");
  const answered = messages.some(message => message.kind === "outcome" && message.status === "settled" && message.origin?.kind === "user");
  const outcome = failed ? "failed" : done ? "done" : stopped ? "stopped" : answered ? "answered" : undefined;
  const tone: AgentTone = need ? "need" : failed ? "failed" : done ? "done" : stopped ? "stopped" : "quiet";
  return { kind: need ? "waiting" : "ended", work: { key: "report", label, live: false, wave: false }, tone, ...(outcome ? { outcome } : {}) };
}
