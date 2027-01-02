import type { HostDataSource } from "@minicode/host";
import type { ActiveSessions, AgentMessage, AgentModeReceipt, AutomationSender, EndReason, HostSessionSummary, JobSender, QueuedMessage, WatchedSessions } from "@minicode/protocol";
import { isSending } from "./pendingSend";
import { isSessionBusy, isSessionWorking, sessionRowStatus, type SessionRowStatus, type SessionStatusFields } from "./sessionList";
import { AGENT_DONE, agentSettingChangeLabel } from "./agentRows";
import { sessionDisplayTitle, type HarnessId } from "./labels";

/**
 * The agents a session starts through `minicode-cli` (D237), as both apps show them: the tree
 * the list rows' `parentSessionId` links make, a parent's status over its agents, and the two
 * calls the apps make about them.
 */

/** A session's list row as the agent tree reads it; `mascot` is the session's, as `sessionMascot` reads it. */
export type AgentRow = Pick<HostSessionSummary, "id" | "title" | "status" | "needsInput" | "attention" | "createdAt" | "parentSessionId"> & { mascot?: string | null };

/** How deep attached agents nest below the session the user started (backend `MAX_AGENT_DEPTH`). */
const MAX_AGENT_DEPTH = 3;
const CHAIN_SEPARATOR = " › ";

/** Sets what the session's agent may do through `minicode-cli`. A child refuses all but `off` (`attached_session`). */
export function setAgentMode(host: HostDataSource, sessionId: string, mode: "operator" | "orchestrate" | "off", env?: string): Promise<AgentModeReceipt> {
  return host.call("sessions.setAgentMode", { sessionId, mode }, { env });
}

/** Follows the sessions `sessionId` started or watches, children first in start order; returns the close. */
export function watchAgents(host: HostDataSource, sessionId: string, onChange: (list: WatchedSessions) => void, env?: string): () => void {
  const subscription = host.subscribe("agents.watching", { sessionId }, { snapshot: onChange, event: onChange }, { env });
  return () => subscription.close();
}

/** An `agents.active` entry: an attached session at work, or an attached ancestor of one. */
export type ActiveAgent = ActiveSessions["sessions"][number];

/**
 * Follows machine `env`'s attached sessions at work and their attached ancestors; returns the
 * close. `end` hears every termination but the caller's own close, after which nothing changes.
 */
export function watchActiveAgents(
  host: Pick<HostDataSource, "subscribe">,
  handlers: { change: (agents: readonly ActiveAgent[]) => void; end: (reason: EndReason) => void },
  env?: string,
): () => void {
  const change = (value: ActiveSessions) => handlers.change(value.sessions);
  const subscription = host.subscribe("agents.active", {}, {
    snapshot: change,
    event: change,
    end: (reason) => { if (reason !== "unsubscribed") handlers.end(reason); },
  }, { env });
  return () => subscription.close();
}

const byCreation = (a: AgentRow, b: AgentRow) => a.createdAt - b.createdAt || a.id.localeCompare(b.id);

export type AgentTree<T extends AgentRow = AgentRow> = { readonly byId: ReadonlyMap<string, T>; readonly byParent: ReadonlyMap<string, readonly T[]> };
type Rows<T extends AgentRow> = readonly T[] | AgentTree<T>;

export function agentTree<T extends AgentRow>(rows: Rows<T>): AgentTree<T> {
  if ("byParent" in rows) return rows;
  const byId = new Map<string, T>(), byParent = new Map<string, T[]>();
  for (const row of rows) {
    byId.set(row.id, row);
    if (!row.parentSessionId) continue;
    const list = byParent.get(row.parentSessionId);
    if (list) list.push(row);
    else byParent.set(row.parentSessionId, [row]);
  }
  for (const list of byParent.values()) if (list.length > 1) list.sort(byCreation);
  return { byId, byParent };
}

/**
 * The sessions `parentId` started, in `order` (the ids `watchAgents` lists) when given, else in
 * the order they were created; children `order` leaves out come last, by creation.
 */
export function childrenOf<T extends AgentRow>(rows: Rows<T>, parentId: string, order?: readonly string[]): T[] {
  const children = "byParent" in rows ? [...rows.byParent.get(parentId) ?? []] : rows.filter((row) => row.parentSessionId === parentId).sort(byCreation);
  if (!order) return children;
  const rank = new Map(order.map((id, index) => [id, index]));
  return children.sort((a, b) => (rank.get(a.id) ?? Infinity) - (rank.get(b.id) ?? Infinity) || byCreation(a, b));
}

/** How many of a session's agents work (a turn, or their own background subagents) and how many wait on the user. */
export type AgentCounts = { running: number; waiting: number };

type CountedAgent = Partial<Pick<HostSessionSummary, "id" | "status" | "needsInput" | "sending" | "backgroundTasks" | "backgroundAgents">>;

/** Counts `agents`: one waiting on the user counts as waiting, not running (core `isSessionWorking`). */
export function countAgents(agents: readonly CountedAgent[]): AgentCounts {
  let running = 0, waiting = 0;
  let seen: Set<string> | undefined;
  for (const agent of agents) {
    if (agent.id !== undefined) {
      seen ??= new Set();
      if (seen.has(agent.id)) continue;
      seen.add(agent.id);
    }
    if (agent.needsInput) waiting++;
    else if (isSessionBusy(agent)) running++;
  }
  return { running, waiting };
}

/** Why an agent row sits with the waiting or working agents when its own state doesn't put it there. */
export type SubAgentStatus = { kind: "needs" | "working" | "background"; label: string; question: boolean };

/**
 * What the agents `below` an agent row (at any depth) place it by in an agents list: one waiting
 * on the user lifts it to the top, else one at work, then one in the background, keeps it with
 * the working rows. A failure below lifts nothing (owner, 2026-10-22). The label is the row's
 * status words when its own state is settled.
 */
export function subAgentStatus(below: readonly (Pick<HostSessionSummary, "status" | "needsInput" | "backgroundTasks" | "attention" | "sending"> & Partial<Pick<HostSessionSummary, "backgroundAgents">>)[]): SubAgentStatus | undefined {
  const waiting = below.find((row) => row.needsInput);
  if (waiting) {
    const question = waiting.attention?.kind === "question";
    return { kind: "needs", label: question ? "Sub-agent asking…" : "Sub-agent waiting for approval…", question };
  }
  if (below.some(row => isSessionWorking(row) || isSending(row))) return { kind: "working", label: "Sub-agent working…", question: false };
  return below.some(row => isSessionBusy(row)) ? { kind: "background", label: "Sub-agent in background…", question: false } : undefined;
}

/** Each parent's counts over the agents it started directly, for the parents with one running or waiting. */
export function agentCountsByParent(rows: readonly (CountedAgent & Partial<Pick<AgentRow, "parentSessionId">>)[]): ReadonlyMap<string, AgentCounts> {
  const counts = new Map<string, AgentCounts>();
  let seen: Set<string> | undefined;
  for (const row of rows) {
    if (row.id !== undefined) {
      seen ??= new Set();
      if (seen.has(row.id)) continue;
      seen.add(row.id);
    }
    if (!row.parentSessionId) continue;
    const waiting = row.needsInput ? 1 : 0;
    const running = !waiting && isSessionBusy(row) ? 1 : 0;
    if (!(running || waiting)) continue;
    const sum = counts.get(row.parentSessionId);
    counts.set(row.parentSessionId, sum ? { running: sum.running + running, waiting: sum.waiting + waiting } : { running, waiting });
  }
  return counts;
}

/** Every agent below `rootId`, level by level, at most three levels deep; a cycle ends the walk. */
export function descendantsOf<T extends AgentRow>(rows: Rows<T>, rootId: string): T[] {
  const { byParent } = agentTree(rows);
  const seen = new Set([rootId]), found: T[] = [];
  let level: readonly string[] = [rootId];
  for (let depth = 0; depth < MAX_AGENT_DEPTH && level.length; depth++) {
    const next: T[] = [];
    for (const id of level) for (const child of byParent.get(id) ?? []) {
      if (seen.has(child.id)) continue;
      seen.add(child.id);
      next.push(child);
    }
    found.push(...next);
    level = next.map((row) => row.id);
  }
  return found;
}

/** What Stop all ends under an idle session (backend D283), by title, and what it leaves running. */
export type StopAllWork = {
  /** The agents below that run a turn or background work, then the session's own background agents. */
  agents: readonly string[];
  /** The session's background commands. */
  commands: readonly string[];
  /** Background work its harness can't stop, as the dialog names it: the session's own tasks, then each agent's below. */
  kept: readonly string[];
};

/**
 * What Stop all would end under `session`, with `below` the agents under it at any depth. The
 * daemon's stop ends a turn or background work, not a message in its Undo window. OpenCode sends
 * nothing for a stop with no turn running (backend `opencode/session.rs` `interrupt`), so its
 * background work is `kept`, even under an agent whose turn it stops.
 */
export function stopAllWork(
  session: { harness: string; backgroundTasks?: readonly string[] | null; backgroundAgents?: number | null },
  below: readonly (AgentRow & Partial<Pick<HostSessionSummary, "backgroundTasks" | "harness">>)[],
): StopAllWork {
  const tasks = session.backgroundTasks ?? [];
  const keptHere = session.harness === "opencode" ? tasks : [];
  const stopped = keptHere.length ? [] : tasks;
  const own = Math.min(session.backgroundAgents ?? 0, stopped.length);
  const running = below.filter((row) => row.status === "running" || ((row.backgroundTasks ?? 0) > 0 && row.harness !== "opencode"));
  const keptBelow = below.filter((row) => (row.backgroundTasks ?? 0) > 0 && row.harness === "opencode");
  return { agents: [...running.map((row) => row.title), ...stopped.slice(0, own)], commands: stopped.slice(own),
    kept: [...keptHere, ...keptBelow.map((row) => `${row.title}'s background work`)] };
}

/** Up to three names, then how many more: "A, B and 3 more". */
function names(list: readonly string[]): string {
  const shown = list.length > 3 ? [...list.slice(0, 3), `${list.length - 3} more`] : list;
  return shown.length > 1 ? `${shown.slice(0, -1).join(", ")} and ${shown[shown.length - 1]}` : shown.join("");
}

/** The Stop all confirmation's line: what stops, then what keeps running. */
export function stopAllMessage(work: StopAllWork): string {
  const counted = (list: readonly string[], noun: string) => `${list.length} ${noun}${list.length === 1 ? "" : "s"} (${names(list)})`;
  const stops = [
    ...(work.agents.length ? [counted(work.agents, "agent")] : []),
    ...(work.commands.length ? [counted(work.commands, "background command")] : []),
  ];
  return [
    ...(stops.length ? [`This stops ${stops.join(" and ")}.`] : []),
    ...(work.kept.length ? [`OpenCode can't stop its background work, so ${names(work.kept)} ${work.kept.length === 1 ? "keeps" : "keep"} running.`] : []),
  ].join(" ");
}

/**
 * The titles from `rootId`'s child down to `sessionId`, such as "Token fixer › Fixture builder".
 * A session that is not an agent below `rootId` reads as its own title, and an unknown one as "".
 */
export function chainLabel(rows: Rows<AgentRow>, rootId: string, sessionId: string): string {
  const { byId } = agentTree(rows);
  const own = byId.get(sessionId);
  if (!own) return "";
  const chain: AgentRow[] = [];
  for (let row: AgentRow | undefined = own; row && chain.length < MAX_AGENT_DEPTH; row = byId.get(row.parentSessionId ?? "")) {
    chain.unshift(row);
    if (row.parentSessionId === rootId) return chain.map((item) => item.title).join(CHAIN_SEPARATOR);
  }
  return own.title;
}

/** The agents below `rootId` and the `extra` sessions (an Operator's), in that order, each once. */
function members<T extends AgentRow>(tree: AgentTree<T>, rootId: string, extra: readonly string[]): T[] {
  const list = descendantsOf(tree, rootId);
  if (!extra.length) return list;
  const seen = new Set([rootId, ...list.map((row) => row.id)]);
  for (const id of extra) {
    const row = tree.byId.get(id);
    if (row && !seen.has(id)) { seen.add(id); list.push(row); }
  }
  return list;
}

/**
 * A parent's row status over its agents: needs you when it, an agent below it or an `extra`
 * session waits on the user; else working when any of them runs, or one below it sends; else
 * its own sending; else background when any of them has only background commands running; else
 * its own status.
 */
export function aggregateRowStatus(rows: Rows<AgentRow & SessionStatusFields>, rootId: string, extra: readonly string[] = []): SessionRowStatus {
  const tree = agentTree(rows), root = tree.byId.get(rootId);
  const own = root ? sessionRowStatus(root) : "idle";
  const others = members(tree, rootId, extra);
  if (own === "needs" || others.some((row) => row.needsInput)) return "needs";
  if (own === "working" || others.some(row => isSessionWorking(row) || isSending(row))) return "working";
  if (own === "sending") return "sending";
  if (own === "failed") return "failed";
  if (own === "background" || others.some(row => isSessionBusy(row))) return "background";
  return own;
}

/**
 * The first agent below `rootId` (level by level), then the first `extra` session, that waits on
 * the user, with its chain label and what it waits on. The root's own wait is not included.
 */
export function firstWaiting(rows: Rows<AgentRow>, rootId: string, extra: readonly string[] = []): { sessionId: string; label: string; title: string } | undefined {
  const tree = agentTree(rows), row = members(tree, rootId, extra).find((item) => item.needsInput);
  return row && { sessionId: row.id, label: chainLabel(tree, rootId, row.id), title: row.attention?.title ?? "" };
}

/**
 * The turn a child sits under: turn i holds `[turnStarts[i], turnStarts[i + 1])` and the last
 * turn is open, so a child created exactly at a turn's start belongs to that turn; a child from
 * before the first turn sits under it. -1 when there are no turns. `turnStarts` ascend.
 */
export function turnForChild(turnStarts: readonly number[], createdAt: number): number {
  if (!turnStarts.length) return -1;
  let index = 0;
  for (let i = 1; i < turnStarts.length && turnStarts[i] <= createdAt; i++) index = i;
  return index;
}

const REPORT_KINDS = new Set(["outcome", "attention", "notice"]);

/** Reports and passive action notices, not tasks or conversational messages. */
export function isAgentReport(message: Pick<AgentMessage, "kind">): boolean {
  return REPORT_KINDS.has(message.kind);
}

/**
 * Whether another session's queued message is steering into the running turn: an agent's message
 * always steers a running session, and the daemon keeps it queued until the harness takes it in,
 * so it shows as steered, without the queue's pause or a Queued tag.
 */
export function isAgentSteer(message: Pick<QueuedMessage, "followUp" | "agentMessages">, running: boolean): boolean {
  return running && message.followUp === "steer" && !!message.agentMessages?.length;
}

/**
 * What an agent's user block or queued message says, never its raw `<minicode>` text: a
 * `report` when every message is an outcome or attention report, else a `message` (a task or a
 * follow-up). `from` is the first sender's session id, and `automation` names the automation that
 * sent it instead; bodies join with a blank line. Undefined for the user's own block.
 */
export function agentEnvelope(block: { agentMessages?: readonly AgentMessage[] }): { kind: "report" | "message"; from: string; automation?: AutomationSender; job?: JobSender; body: string } | undefined {
  const messages = block.agentMessages ?? [];
  if (!messages.length) return undefined;
  const report = messages.every((message) => REPORT_KINDS.has(message.kind));
  const shown = report ? messages : messages.filter((message) => !REPORT_KINDS.has(message.kind));
  const automation = shown[0].automation;
  const job = shown[0].job;
  return { kind: report ? "report" : "message", from: shown[0].from, ...(automation ? { automation } : {}), ...(job ? { job } : {}), body: shown.map((message) => message.body).join("\n\n") };
}

/**
 * Who a message reads as coming from, in every app: the automation's name as it was stamped when
 * it fired, so a renamed or deleted one still draws, else the sending session's `title`, else
 * `fallback`. `automation` tells the app to draw the automation icon in place of a session's face.
 */
export function agentSender(message: { automation?: AutomationSender | null; job?: JobSender | null }, sender: { title: string | null | undefined; harness?: string | null } | undefined, fallback: string): { name: string; automation: boolean } {
  if (message.job) return { name: `${message.job.title} · ${message.job.machine}`, automation: false };
  if (message.automation) return { name: message.automation.name, automation: true };
  const title = sender?.title && sender.harness ? sessionDisplayTitle(sender.title, sender.harness as HarnessId) : sender?.title;
  return { name: title || fallback, automation: false };
}

/**
 * The words a report's row shows after its sender: how an outcome ended or what an attention
 * waits on, in the agent rows' words. Undefined for a task, a message or a status it doesn't know.
 */
export function reportStatus(message: Pick<AgentMessage, "kind" | "status"> & Partial<Pick<AgentMessage, "origin" | "stoppedBy" | "action" | "change">>): { label: string; failed: boolean } | undefined {
  if (!isAgentReport(message)) return undefined;
  if (message.kind === "notice") {
    const label = message.action === "configure" ? agentSettingChangeLabel(message.change ? [message.change] : [])
      : ({ message: "Messaged by you", archive: "Archived by you", unarchive: "Unarchived by you", delete: "Deleted by you", discard: "Discarded by you", resume: "Resumed by you" } as Record<string, string>)[message.action ?? ""];
    return label ? { label, failed: false } : undefined;
  }
  switch (message.status) {
    case "settled": return { label: message.origin?.kind === "user" ? "Answered you" : AGENT_DONE, failed: false };
    case "failed": return { label: "Failed", failed: true };
    case "stopped":
    case "interrupted": return { label: message.stoppedBy?.kind === "user" ? "Stopped by you" : "Stopped", failed: false };
    case "approval": return { label: "Needs approval", failed: false };
    case "question": return { label: "Has a question", failed: false };
    default: return undefined;
  }
}

/** Operator is offered only to a session the user started; a child refuses it. */
export function canUseOperator(session: { parentSessionId?: string | null }): boolean {
  return !session.parentSessionId;
}
