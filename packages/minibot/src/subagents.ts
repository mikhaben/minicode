import {
  AGENT_PRIORITY, agentFailureReason, builtinFailureReason, builtinRunsOf, isEffortSettingId, nativeAgentStatus, nativeControls,
  nativeRunActions, sessionDisplayTitle, turnForChild, type AgentStatusFields, type BuiltinRun, type HarnessId, type NativeControls,
} from "@minicode/core";
import { isKnownBlock, type AgentStep, type HostSession, type HostSessionSummary, type NativeInteraction, type WatchedSession, type WatchedSessions } from "@minicode/protocol";
import { DEFAULT_SHAPE, FACE_COLORS, SHAPES } from "./shapes";
import type { ShapeId, Tone } from "./types";
import { agentStatus, builtinAgentStatus, sessionAgentStatus, type AgentTone, type AgentStatusView } from "./agentStatus";

/**
 * MiniBot's sub-agents panel (plan 2026-10-26-minibot-polish task 9.1, mock round 6): the home
 * session's Minicode agents (its `agents.watching` children) and the harness's own runs
 * (`builtinRunsOf`), in core's words, for both apps to render.
 */

/** A Minicode agent wears its own mascot (`agentMascot`); a built-in run is a small grey Mini (mock Assumption 5). */
export type SubagentFace = { kind: "session"; sessionId: string; mascot: Mascot } | { kind: "helper" };

type RowBase = {
  /** Unique across both kinds. */
  id: string;
  title: string;
  face: SubagentFace;
  /** The face moves: the run works. */
  busy: boolean;
  view: AgentStatusView;
  reason?: string;
  /** It waits on the user's approval or answer, native interactions included (`needsInput` ignores them). */
  needsYou: boolean;
  harness?: string;
  model?: string;
  effort?: string;
  /** Core's `AGENT_PRIORITY` group, for apps that hold row places (`orderSessionsByPriority`). */
  priority: number;
  /** It waits or works, so it never folds under Earlier. */
  active: boolean;
  /** When it started, in ms: newer rows lead their group. */
  at: number;
  /** The user block that opened the home turn it belongs to, when the transcript still has one. */
  turnId?: string;
};

/** A panel row: a Minicode agent opens its own (read-only) session; a built-in run opens `subagentRunView`. */
export type SubagentAgentRow = RowBase & { kind: "agent"; sessionId: string; deleted: boolean; fields: AgentStatusFields };
export type SubagentBuiltinRow = RowBase & { kind: "builtin"; run: BuiltinRun };
export type SubagentRow = SubagentAgentRow | SubagentBuiltinRow;

/** The panel's groups, each in display order; `earlier` holds settled rows of older turns, newest first. */
export type SubagentPanel = {
  agents: readonly SubagentAgentRow[]; builtin: readonly SubagentBuiltinRow[]; earlier: readonly SubagentRow[]; count: number;
  /** The watched children and the archived ones the machine lists, for receipt identity and explicit read-only opens, not list membership. */
  children: readonly SubagentAgentRow[];
};

/** The tone a session's face takes from its id, in a sub-agent row and wherever the app shows that session. */
export function sessionTone(sessionId: string): Tone {
  const hash = Array.from(sessionId).reduce((value, letter) => value + letter.charCodeAt(0), 0);
  return (["t1", "t2", "t3", "t4"] as const)[hash % 4]!;
}

/** A sub-agent's face: one of the profile shapes in one of the profile colors. */
export type Mascot = { shape: ShapeId; color: string };
/** The main session and the face its profile picked, which no agent it starts may wear. */
export type MainFace = { sessionId?: string; shape?: string; color?: string };
const MASCOTS: readonly Mascot[] = SHAPES.flatMap(shape => FACE_COLORS.map(color => ({ shape: shape.id, color: color.value })));
/** FNV-1a: session ids share a time prefix, so a sum of their letters would barely spread. */
function mascotIndex(sessionId: string): number {
  let hash = 0x811c9dc5;
  for (const letter of sessionId) hash = Math.imul(hash ^ letter.charCodeAt(0), 0x01000193);
  return (hash >>> 0) % MASCOTS.length;
}
/**
 * The mascot of sub-agent `sessionId`, random by its id, so every client and every screen draws the same one
 * with nothing stored. It steps past `parent`, the face of the session that started it.
 */
export function agentMascot(sessionId: string, parent?: Mascot): Mascot {
  const own = mascotIndex(sessionId), mascot = MASCOTS[own]!;
  const taken = parent && mascot.shape === parent.shape && mascot.color.toLowerCase() === parent.color.toLowerCase();
  return taken ? MASCOTS[(own + 1) % MASCOTS.length]! : mascot;
}
/** The mascot session `sessionId` wears up its chain of parents: the profile's on the main session, none on a side chat, which keeps its pebble. */
export function sessionMascot(sessionId: string, parentOf: (sessionId: string) => string | null | undefined, main?: MainFace): Mascot | undefined {
  if (sessionId === main?.sessionId) return { shape: (main.shape ?? DEFAULT_SHAPE) as ShapeId, color: main.color ?? "" };
  const parent = parentOf(sessionId);
  return parent ? agentMascot(sessionId, sessionMascot(parent, parentOf, main)) : undefined;
}

/** Within one priority group the mock's finer order: waiting on you before failed, running before background. */
const RANK: Record<AgentTone, number> = { need: 0, failed: 1, run: 2, background: 3, done: 4, stopped: 4, quiet: 4 };

type Draft = Omit<RowBase, "id" | "title" | "face" | "harness" | "model" | "effort" | "at" | "turnId">;

function rowWords(view: AgentStatusView): Draft {
  const needsYou = view.kind === "waiting";
  const busy = view.kind === "running" || view.kind === "sending" || view.kind === "background";
  const active = needsYou || busy;
  const priority = needsYou || view.tone === "failed" ? AGENT_PRIORITY.needs : active ? AGENT_PRIORITY.working : view.kind === "ended" ? AGENT_PRIORITY.done : AGENT_PRIORITY.idle;
  return { view, needsYou, busy, active, priority };
}

function agentRow(item: WatchedSession, turn: (at: number) => string | undefined, mascot: Mascot, followed?: HostSession): SubagentAgentRow | undefined {
  const row = item.row ?? undefined;
  const tombstone = item.tombstone ?? undefined;
  if (!row && !tombstone) return undefined;
  const harness = row?.harness ?? tombstone?.harness ?? undefined;
  const effort = Object.entries(row?.modelSettings ?? {}).find(([key]) => isEffortSettingId(key))?.[1];
  const at = row?.createdAt ?? tombstone?.createdAt ?? tombstone!.deletedAt;
  const turnId = turn(at);
  const title = row ? sessionDisplayTitle(row.title, harness as HarnessId) || "Untitled" : tombstone!.title;
  const fields: AgentStatusFields = { ...row, tombstone };
  const session = followed?.session.id === item.sessionId ? followed.session : undefined;
  const words = rowWords(session ? sessionAgentStatus(fields, session) : agentStatus(fields));
  const reason = words.view.tone === "failed" ? agentFailureReason(fields) : undefined;
  return {
    kind: "agent", id: `agent:${item.sessionId}`, sessionId: item.sessionId, deleted: !row, title,
    face: { kind: "session", sessionId: item.sessionId, mascot },
    fields, ...words, ...(reason ? { reason } : {}),
    ...(harness ? { harness } : {}), ...(session?.model ? { model: session.model } : {}), ...(effort ? { effort } : {}), at, ...(turnId ? { turnId } : {}),
  };
}

function builtinWords(run: BuiltinRun): Draft {
  const view = builtinAgentStatus(run);
  const words = rowWords(view);
  const native = run.native && nativeAgentStatus(run.native);
  const priority = native && (native.kind === "unknown" || native.kind === "unavailable") ? native.failed ? AGENT_PRIORITY.needs : AGENT_PRIORITY.done
    : native?.kind === "running" && native.failed ? AGENT_PRIORITY.needs : words.priority;
  return { ...words, priority };
}

/** The tool call that spawned a run: a native run's linked block, a tool-only run's own id. */
const spawningBlockId = (run: BuiltinRun) => run.blockId ?? (run.native ? undefined : run.id);

/** The home's turns: the user blocks that opened one, their start times ascending, and the turn each block sits in. */
function homeTurns(value: HostSession): { ids: string[]; starts: number[]; blockTurn: Map<string, number> } {
  const ids: string[] = [], starts: number[] = [], blockTurn = new Map<string, number>();
  for (const block of value.session.blocks ?? []) {
    if (isKnownBlock(block) && block.role === "user" && !block.draft && block.startedAt != null) {
      ids.push(block.id);
      starts.push(block.startedAt);
    }
    blockTurn.set(block.id, Math.max(0, ids.length - 1));
  }
  return { ids, starts, blockTurn };
}

const inOrder = (a: { row: SubagentRow; index: number }, b: { row: SubagentRow; index: number }) =>
  a.row.priority - b.row.priority || RANK[a.row.view.tone] - RANK[b.row.view.tone] || b.row.at - a.row.at || b.index - a.index;

/**
 * The panel over the home session and its `agents.watching` list (`undefined` while it loads).
 * Rows that wait or work, and the settled rows of the latest turn that started a sub-agent, stay in
 * their group; settled rows of older turns fold under Earlier, newest first (mock Assumption 3).
 * Only the home's children are sub-agents: the sessions it started under Operator or watches are not.
 * `listed` is the machine's list rows: an archived child has left the watch, and only they still name it.
 */
export function subagentPanel(home: HostSession, watching: WatchedSessions | undefined, followed?: ReadonlyMap<string, HostSession>, listed: readonly HostSessionSummary[] = [], main?: MainFace): SubagentPanel {
  const parents = new Map(listed.map(row => [row.id, row.parentSessionId]));
  parents.set(home.session.id, home.session.parentSessionId);
  const invoker = sessionMascot(home.session.id, id => parents.get(id), main);
  const mascotOf = (sessionId: string) => agentMascot(sessionId, invoker);
  const turns = homeTurns(home);
  const turnIndex = new Map(turns.ids.map((id, index) => [id, index]));
  const turnAt = (at: number) => turns.ids[turnForChild(turns.starts, at)];
  const children = (watching?.sessions ?? []).flatMap(item => {
    const row = item.relation === "child" ? agentRow(item, turnAt, mascotOf(item.sessionId), followed?.get(item.sessionId)) : undefined;
    return row ? [row] : [];
  });
  const agents = children.filter(row => !row.deleted);
  const watched = new Set(children.map(row => row.sessionId));
  const archived = listed.flatMap(row => {
    const child = row.archived && row.parentSessionId === home.session.id && !watched.has(row.id) ? agentRow({ sessionId: row.id, relation: "child", reports: true, row: { ...row, needsInput: !!row.needsInput } }, turnAt, mascotOf(row.id)) : undefined;
    return child ? [child] : [];
  });
  const builtin = builtinRunsOf(home).map((run): SubagentBuiltinRow => {
    const at = run.startedAt ?? 0;
    const spawnedBy = spawningBlockId(run);
    const turn = spawnedBy !== undefined ? turns.blockTurn.get(spawnedBy) : run.startedAt !== undefined ? turnForChild(turns.starts, run.startedAt) : undefined;
    const turnId = turn !== undefined ? turns.ids[turn] : undefined;
    const effort = run.native?.effort ?? undefined;
    const words = builtinWords(run), reason = words.view.tone === "failed" ? builtinFailureReason(run) : undefined;
    return {
      kind: "builtin", id: `builtin:${run.id}`, run, title: run.name, face: { kind: "helper" }, ...words, ...(reason ? { reason } : {}),
      harness: home.session.harness, ...(run.model ? { model: run.model } : {}), ...(effort ? { effort } : {}), at, ...(turnId ? { turnId } : {}),
    };
  });
  const turnOf = (row: SubagentRow) => row.turnId === undefined ? -1 : turnIndex.get(row.turnId)!;
  const latest = [...agents, ...builtin].reduce((max, row) => Math.max(max, turnOf(row)), -1);
  const folds = (row: SubagentRow) => !row.active && turnOf(row) < latest;
  const sorted = <T extends SubagentRow>(rows: readonly T[]) => rows.map((row, index) => ({ row, index })).sort(inOrder).map(item => item.row);
  const earlier = [...agents, ...builtin].map((row, index) => ({ row, index })).filter(item => folds(item.row))
    .sort((a, b) => turnOf(b.row) - turnOf(a.row) || b.row.at - a.row.at || b.index - a.index).map(item => item.row);
  return { agents: sorted(agents.filter(row => !folds(row))), builtin: sorted(builtin.filter(row => !folds(row))), earlier, count: agents.length + builtin.length, children: [...children, ...archived] };
}

/** What the feed pill and the header button say about some rows: how many, how many of each, and the faces that lead. */
export type SubagentSummary = {
  count: number; needsYou: number; working: number; background: number; failed: number; done: number;
  /** Any row waits on the user. */
  attention: boolean;
  /** The first three rows in panel order, for the face stack. */
  faces: readonly SubagentRow[];
  lead?: SubagentRow;
};

/** The summary of `rows`, such as a panel's rows or one turn's. */
export function subagentSummary(rows: readonly SubagentRow[]): SubagentSummary {
  const count = (tone: AgentTone) => rows.filter(row => row.view.tone === tone).length;
  const needsYou = rows.filter(row => row.needsYou).length;
  const working = count("run"), background = count("background"), failed = count("failed"), done = count("done");
  const faces = rows.map((row, index) => ({ row, index })).sort(inOrder).slice(0, 3).map(item => item.row);
  return { count: rows.length, needsYou, working, background, failed, done, attention: needsYou > 0, faces, ...(faces[0] ? { lead: faces[0] } : {}) };
}

/** A built-in run opened in the panel, read only: what Mini asked, its steps, and how it ended or what it waits on. */
export type SubagentRunView = {
  brief: string;
  /** Every step but the result. */
  steps: readonly AgentStep[];
  /** Once it ended: the report when the transcript kept one, else its last message step (round-6 Amendment). */
  result?: string;
  /** Once it ended: "Done · N steps", "Failed after N steps", or its status words. */
  ending?: string;
  refusal?: string;
  /** The approvals and questions it waits on that can be answered now. */
  interactions: readonly NativeInteraction[];
  /** The native run's control targets; none for a run the harness reported no agent for. */
  controls?: NativeControls;
  /** Which controls to show (core `nativeRunActions`). */
  actions: { live: boolean; stop: boolean; message: boolean };
  /** The pill where a composer would be: harness, model and effort (mock `subagent-pill` 01). */
  runtime: { harness: string; model?: string; effort?: string };
};

const steps = (n: number) => `${n} step${n === 1 ? "" : "s"}`;

/** `row`, a built-in row of `subagentPanel(home, …)`, opened. */
export function subagentRunView(home: HostSession, row: SubagentBuiltinRow): SubagentRunView {
  const { run } = row;
  const spawnedBy = spawningBlockId(run);
  const block = spawnedBy === undefined ? undefined : home.session.blocks?.find(item => item.id === spawnedBy);
  const trail: readonly AgentStep[] = block && isKnownBlock(block) && block.role === "tool" ? block.agentRun?.steps ?? [] : [];
  const last = trail[trail.length - 1];
  const settled = !row.active;
  const closing = settled && !run.report && last?.kind === "message" && last.text.trim() ? last : undefined;
  const shown = closing ? trail.slice(0, -1) : trail;
  const result = settled ? run.report ?? closing?.text.trim() : undefined;
  const tools = trail.filter(item => item.kind === "tool").length;
  const ending = !settled ? undefined : row.view.tone === "done" ? `Done · ${steps(tools)}` : row.view.tone === "failed" ? `Failed after ${steps(tools)}` : row.view.work.label;
  const controls = run.native ? nativeControls(run.native) : undefined;
  const operation = run.native?.lastOperation;
  const refusal = operation && (operation.admission === "refused" || operation.admission === "uncertain") ? operation.reason ?? row.view.work.label : undefined;
  return {
    brief: run.brief, steps: shown, ...(result ? { result } : {}), ...(ending ? { ending } : {}), ...(refusal ? { refusal } : {}),
    interactions: controls?.interactions ?? [], ...(controls ? { controls } : {}),
    actions: run.native ? nativeRunActions(run.native) : { live: run.state === "working", stop: false, message: false },
    runtime: { harness: home.session.harness, ...(row.model ? { model: row.model } : {}), ...(row.effort ? { effort: row.effort } : {}) },
  };
}

/** The archived chats a person restores, newest first. An agent's archived sub-agents stay off this list; the home session reaches them through its CLI. */
export function archivedSideChats<T extends Pick<HostSessionSummary, "archived" | "parentSessionId" | "updatedAt">>(rows: readonly T[]): T[] {
  return rows.filter(row => row.archived && !row.parentSessionId).sort((a, b) => b.updatedAt - a.updatedAt);
}
