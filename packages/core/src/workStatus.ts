import { isKnownBlock, type Block } from "@minicode/protocol";
import { composeToolTitle, isAgentTool, isEditTool, isExecuteTool, isFailedStatus, isReadTool, isSearchTool } from "./toolCalls";

/**
 * A working agent's one-line status and a settled turn's summary, ported from monocode
 * (`monoWorkStatus.ts`, `transcriptActivity.ts` `toolCategory`, `workSummaryLine`,
 * `subagentFailureSummary`), and the ticker that rolls one status into the next
 * (`MonoWorkTicker.tsx`). Each app maps its own transcript blocks onto `WorkItem`.
 */

/**
 * What a tool call was for. Reads and searches are one thing, looking around, so a grep followed
 * by the file it turned up stays one group.
 */
export type WorkKind = "research" | "edit" | "run" | "agent" | "other";

/** A tool call as the status reads it. The wire's `ToolBlock` fits as it is. */
export type WorkCall = {
  title: string;
  kind?: string | null;
  status?: string | null;
  preview?: { kind?: string | null; path?: string | null; fileName?: string | null; query?: string | null } | null;
  /** Left running by the agent when it yielded; the turn waits on it. */
  background?: boolean;
  streaming?: boolean;
  /** Present when the call asked for approval; `decided` once the user answered. */
  approval?: { decided?: string | null } | null;
};

/**
 * One transcript block: reasoning with text (`thought`), assistant text (`prose`), an
 * interjection the turn absorbed (`note`), any other system row (`status`), a tool call or an
 * approval request (`call`), and everything else (`other`), which the status ignores but which
 * keeps a turn from reading as status rows only.
 */
export type WorkItem =
  | { id: string; type: "thought" | "prose" | "note" | "status" | "other" }
  | { id: string; type: "call"; call: WorkCall };

/**
 * `key` changes when the activity does, even if the words stay the same; `live` statuses hold on
 * screen for `WORK_HOLD_MS`; `wave` is the moving band, off while the user has to act.
 */
export type WorkStatus = { key: string; label: string; live: boolean; wave: boolean };

/** One status tick: the new line pushes the old one up (monocode `MonoWorkTicker.tsx:14`). */
export const WORK_TICK_MS = 340;
/** The least time a live status stays before the next replaces it, so fast calls don't flicker (`MonoWorkTicker.tsx:15`). */
export const WORK_HOLD_MS = 850;
/** One sweep of the wave across a live status (monocode `MonoWorkTicker.tsx:124`, `duration={1.6}`). */
export const WORK_WAVE_MS = 1600;
/** The wave band's half-width, in px per character of the label (monocode `Shimmer.tsx:16`, `spread = 2`). */
export const WORK_WAVE_SPREAD = 2;

const THINKING = ["Thinking…", "Pondering…", "Considering…", "Working it through…"];

/** The wire's transcript as work items. The provider's own todo call stays hidden, as the clients hide it. */
export function workItemsOfBlocks(blocks: readonly Block[]): WorkItem[] {
  return blocks.map((block): WorkItem => {
    const id = block.id;
    if (!isKnownBlock(block)) return { id, type: "other" };
    switch (block.role) {
      case "reasoning": return { id, type: block.text.trim() ? "thought" : "other" };
      case "assistant": return { id, type: block.text.trim() ? "prose" : "other" };
      case "system": return { id, type: block.interjection ? "note" : "status" };
      case "approval": return { id, type: "call", call: { title: block.text, approval: { decided: block.decided ?? null } } };
      case "tool": return block.kind?.toLowerCase() === "tasks" ? { id, type: "other" } : { id, type: "call", call: block };
      default: return { id, type: "other" };
    }
  });
}

/** A call waiting on the user's decision. */
export function callNeedsApproval(call: WorkCall): boolean {
  return !!call.approval && !call.approval.decided;
}

/** monocode `toolCallState`. */
export function callState(call: WorkCall): "pending" | "accepted" | "rejected" {
  const status = call.status?.toLowerCase() ?? "";
  const decided = call.approval?.decided;
  if (decided === "deny" || isFailedStatus(status)) return "rejected";
  if (callNeedsApproval(call)) return "pending";
  if (status === "completed" || status === "success") return "accepted";
  if (call.streaming || status === "in_progress" || status === "pending" || status === "running") return "pending";
  if (decided === "allow" || decided === "cancelled" || !status) return "accepted";
  return "pending";
}

/** monocode `toolCallLabel` without the cwd, which only shortens the path. */
function callLabel(call: WorkCall): string {
  const preview = call.preview ?? undefined;
  return composeToolTitle({
    kind: call.kind ?? undefined,
    title: call.title,
    path: preview?.path ?? preview?.fileName ?? undefined,
    query: preview?.query ?? undefined,
    previewKind: preview?.kind ?? undefined,
  }) || "Working";
}

/** What a call was for (monocode `toolCategory`). */
export function workCallKind(call: WorkCall): WorkKind {
  const kind = call.kind ?? undefined;
  const preview = call.preview ?? undefined;
  const label = callLabel(call);
  if (isAgentTool(kind, call.title)) return "agent";
  if (isEditTool(kind, call.title, preview)) return "edit";
  if (isSearchTool(kind, call.title, preview)) return "research";
  if (isReadTool(kind, call.title, preview)) return "research";
  if (/^(?:Edit|Write)\s+\S/i.test(label)) return "edit";
  if (/^(?:Read|List|Find)\b/i.test(label)) return "research";
  if (isExecuteTool(kind, call.title)) return "run";
  return "other";
}

/** A failed delegated call must stay visible even when the work folds (monocode `subagentFailureSummary`). */
export function subagentFailureSummary(items: readonly WorkItem[]): string | undefined {
  const failed = items.filter(item => item.type === "call" && isAgentTool(item.call.kind ?? undefined, item.call.title) && callState(item.call) === "rejected").length;
  if (failed === 0) return undefined;
  return failed === 1 ? "Subagent failed" : `${failed} subagents failed`;
}

/**
 * A transcript block as the built-in subagent rule reads it: the user block that starts a turn
 * (sent, not a draft, with its start time), a tool call or approval, or anything else.
 */
export type SubagentStep = { id: string; type: "turn" } | { id: string; type: "call"; call: WorkCall } | { id: string; type: "other" };

/**
 * A session's built-in subagent runs, the calls that spawned the harness's own subagents (one
 * still waiting on approval has spawned nothing yet), and the ids of those still running: the
 * latest turn's open ones while the session works, as the daemon counts `runningSubagents`, and an
 * earlier turn's open one while the harness lists it as background work. Any other call left open
 * runs no more. Each app reads its own blocks through `stepOf`.
 */
export function builtinSubagents<T>(blocks: readonly T[], stepOf: (block: T) => SubagentStep, working: boolean, backgroundTasks: readonly string[] = []): { runs: T[]; live: ReadonlySet<string> } {
  const steps = blocks.map(stepOf);
  let start = 0;
  steps.forEach((step, index) => { if (step.type === "turn") start = index; });
  const runs: T[] = [];
  const live = new Set<string>();
  steps.forEach((step, index) => {
    if (step.type !== "call" || callNeedsApproval(step.call) || !isAgentTool(step.call.kind ?? undefined, step.call.title)) return;
    runs.push(blocks[index]);
    if (callState(step.call) === "pending" && ((working && index >= start) || backgroundTasks.includes(step.call.title))) live.add(step.id);
  });
  return { runs, live };
}

type Tally = {
  /** The kinds of work, in the order the agent first did them. */
  order: WorkKind[];
  reads: Set<string>;
  edits: Set<string>;
  searches: number;
  runs: number;
  /** Commands the agent left running when it yielded, and how many still are. */
  background: number;
  backgroundLive: number;
  agents: number;
  others: number;
  /** Interjections the turn absorbed. Status rows count nowhere. */
  notes: number;
};

function tally(items: readonly WorkItem[]): Tally {
  const result: Tally = { order: [], reads: new Set(), edits: new Set(), searches: 0, runs: 0, background: 0, backgroundLive: 0, agents: 0, others: 0, notes: 0 };
  for (const item of items) {
    if (item.type === "note") { result.notes += 1; continue; }
    if (item.type !== "call") continue;
    const { call } = item;
    const preview = call.preview ?? undefined;
    const label = callLabel(call);
    const labelled = label.match(/^(?:Read|List|Edit|Write)\s+(.+)$/i)?.[1];
    const target = preview?.path ?? preview?.fileName ?? labelled ?? item.id;
    const kind = workCallKind(call);
    if (!result.order.includes(kind)) result.order.push(kind);
    switch (kind) {
      case "edit": result.edits.add(target); break;
      case "agent": result.agents += 1; break;
      case "run":
        // A background row is the same command again, waited on: the wait, not one more command.
        if (call.background) {
          result.background += 1;
          if (callState(call) === "pending") result.backgroundLive += 1;
        } else result.runs += 1;
        break;
      case "research":
        if (/^Find\b/i.test(label) || isSearchTool(call.kind ?? undefined, call.title, preview)) result.searches += 1;
        else result.reads.add(target);
        break;
      default: result.others += 1;
    }
  }
  return result;
}

function leafName(path: string): string {
  return path.replace(/^\t+|\t+$/g, "").replace(/[/\\]+$/, "").split(/[/\\]/).filter(Boolean).pop() ?? "";
}

function fileLabel(paths: Set<string>): string {
  const [first] = paths;
  if (paths.size === 1 && first) return leafName(first) || first;
  return `${paths.size} files`;
}

/** What the calls of one kind add up to: "Edited 2 files", "Ran 3 commands". */
function kindSummary(kind: WorkKind, counts: Tally, live: boolean): string {
  switch (kind) {
    case "edit": return `${live ? "Editing" : "Edited"} ${fileLabel(counts.edits)}`;
    case "research":
      if (counts.reads.size > 0 && counts.searches === 0) return `${live ? "Reading" : "Read"} ${fileLabel(counts.reads)}`;
      if (counts.reads.size === 0) return live ? "Searching the project" : "Searched the project";
      return live ? "Exploring the project" : "Explored the project";
    case "run":
      if (counts.backgroundLive > 0) return "Running in background";
      if (counts.runs === 0 && counts.background > 0) return "Finished in background";
      return counts.runs === 1 ? (live ? "Running a command" : "Ran a command") : `${live ? "Running" : "Ran"} ${counts.runs} commands`;
    case "agent":
      return counts.agents === 1 ? (live ? "Running a subagent" : "Ran a subagent") : `${live ? "Running" : "Ran"} ${counts.agents} subagents`;
    default:
      return counts.others === 1 ? (live ? "Running a tool" : "Ran a tool") : `${live ? "Running" : "Ran"} ${counts.others} tools`;
  }
}

/**
 * What a run of work adds up to, one clause per kind in the order the agent first did it: "Read 3
 * files · Edited 2 files · Ran a command" (monocode `workSummaryLine`). While live, the clause for
 * the call in flight is present tense. Absorbed interjections ride along as "N notes"; a run with
 * no calls is its notes, "Status update" when it holds only status rows, else "Thought".
 */
export function workSummaryLine(items: readonly WorkItem[], live = false): string {
  const counts = tally(items);
  const notes = counts.notes === 1 ? "1 note" : counts.notes > 1 ? `${counts.notes} notes` : "";
  if (counts.order.length === 0) {
    if (notes) return notes;
    if (items.length > 0 && items.every(item => item.type === "status")) return "Status update";
    return live ? "Thinking" : "Thought";
  }
  let running: WorkKind | undefined;
  if (live) {
    for (let index = items.length - 1; index >= 0; index -= 1) {
      const item = items[index];
      if (item.type === "call") { running = workCallKind(item.call); break; }
    }
  }
  return [...counts.order.map(kind => kindSummary(kind, counts, kind === running)), ...(notes ? [notes] : [])].join(" · ");
}

const LIVE_LABEL: Record<Exclude<WorkKind, "research">, string> = {
  run: "Running command…", edit: "Editing file…", agent: "Running agent…", other: "Using tool…",
};

/**
 * The status line for a turn (monocode `monoWorkStatus` and the Mono turn header). Settled, it is
 * the turn's summary. Live, it names the latest activity in a few fixed words and never a tool
 * name or path: a call awaiting approval wins, then a pending `question`; a thought or prose
 * rotates through the thinking words, one per new block; `background` running commands replace
 * thinking with what the turn waits on.
 */
export function workStatus(items: readonly WorkItem[], options: { live: boolean; question?: boolean; background?: BackgroundWork }): WorkStatus {
  if (!options.live) return { key: "summary", label: subagentFailureSummary(items) ?? workSummaryLine(items), live: false, wave: false };
  const waiting = items.find(item => item.type === "call" && callNeedsApproval(item.call));
  if (waiting) return { key: `approval:${waiting.id}`, label: "Waiting for approval…", live: true, wave: false };
  if (options.question) return { key: "question", label: "Asking a question…", live: true, wave: false };
  let thought = -1;
  let latest: WorkItem | undefined;
  for (const item of items) {
    if (item.type === "thought" || item.type === "prose") { thought += 1; latest = item; }
    else if (item.type === "call") latest = item;
  }
  if (!latest || latest.type !== "call") {
    const background = options.background;
    if (background && backgroundCount(background) > 0) return backgroundWaitStatus(background);
    return { key: latest?.id ?? "thinking", label: THINKING[Math.max(0, thought) % THINKING.length], live: true, wave: true };
  }
  const { call } = latest;
  if (call.kind === "wait") {
    const active = call.status === "in_progress";
    const background = options.background;
    if (!active && background && backgroundCount(background) > 0) return backgroundWaitStatus(background);
    return { key: latest.id, label: active ? "Waiting…" : "Working…", live: true, wave: true };
  }
  const kind = workCallKind(call);
  const label = kind === "research"
    ? isReadTool(call.kind ?? undefined, call.title, call.preview ?? undefined) ? "Reading file…" : "Exploring project…"
    : LIVE_LABEL[kind];
  return { key: latest.id, label, live: true, wave: true };
}

/**
 * The background work a session's agent left running (backend D278): its tasks' titles, or only
 * how many there are where a list row carries just the count, and how many of them, listed first,
 * are the agent's own subagents and workflows; the rest are commands.
 */
export type BackgroundWork = { tasks: readonly string[] | number; agents?: number | null };

/** A session's background work as its value or its list row carries it; undefined when none runs. */
export function backgroundWorkOf(session: { backgroundTasks?: readonly string[] | number | null; backgroundAgents?: number | null }): BackgroundWork | undefined {
  const tasks = session.backgroundTasks ?? 0;
  const work = { tasks, agents: session.backgroundAgents };
  return backgroundCount(work) > 0 ? work : undefined;
}

function backgroundCount(work: BackgroundWork): number {
  return typeof work.tasks === "number" ? work.tasks : work.tasks.length;
}

const plural = (count: number, word: string) => `${count} ${word}${count === 1 ? "" : "s"}`;

export type BackgroundTaskGroup = { count: number; titles?: readonly string[] };
export function backgroundTaskGroups(work: BackgroundWork): { total: number; agents: BackgroundTaskGroup; commands: BackgroundTaskGroup } {
  const total = backgroundCount(work);
  const agents = Math.min(Math.max(work.agents ?? 0, 0), total);
  const titles = typeof work.tasks === "number" ? undefined : work.tasks;
  return {
    total,
    agents: { count: agents, ...(titles ? { titles: titles.slice(0, agents) } : {}) },
    commands: { count: total - agents, ...(titles ? { titles: titles.slice(agents) } : {}) },
  };
}

/**
 * What a session waits on once its agent yielded with work still running (backend plan
 * 2026-10-14-harness-wakeups W10): a live turn whose latest step is a thought, and an idle session
 * with background work, on its turn line and its agent rows. It says how many agents and commands
 * run, then the titles the harness gave them, such as "Background agent · Review the change…". Its
 * key is "background-agents" while any of the agent's own subagents runs, so the session works,
 * else "background" (backend D278).
 */
export function backgroundWaitStatus(work: BackgroundWork): WorkStatus {
  const groups = backgroundTaskGroups(work);
  const agents = groups.agents.count;
  const commands = groups.commands.count;
  const kinds = agents && commands ? `${plural(agents, "background agent")}, ${plural(commands, "command")}`
    : agents ? agents === 1 ? "Background agent" : plural(agents, "background agent")
    : commands === 1 ? "Background command" : plural(commands, "background command");
  const titles = typeof work.tasks === "number" ? [] : work.tasks;
  return { key: agents ? "background-agents" : "background", label: `${kinds}${titles.length ? ` · ${titles.join(", ")}` : ""}…`, live: true, wave: true };
}

/**
 * The status line a turn nobody typed opens with (backend W1, W10): "Background task finished" and
 * the first line of what finished when the harness said; for a model fallback, the daemon's line
 * naming the model that failed and the one that took over; else "Agent continued".
 */
export function wakeLine(wake: { reason: string; summary?: string | null }): string {
  const summary = wake.summary?.trim().split("\n", 1)[0]?.trim();
  if (wake.reason === "fallback") return summary || "Continued on a fallback model";
  if (wake.reason !== "background") return "Agent continued";
  return summary ? `Background task finished · ${summary}` : "Background task finished";
}

function sameStatus(a: WorkStatus, b: WorkStatus): boolean {
  return a.key === b.key && a.label === b.label && a.live === b.live && a.wave === b.wave;
}

/** What a ticker shows: the current value and, during a tick, the one it pushes out. */
export type TickerFrame<T = WorkStatus> = { current: T; previous: T | null; sequence: number };

/**
 * The ticker's timing (monocode `MonoWorkTicker.tsx:25-79`), apart from any view and any value. A
 * new value replaces the shown one at once, unless a tick is still moving (`WORK_TICK_MS`) or a
 * `held` value has been shown for less than `WORK_HOLD_MS`; then it waits, and a burst in the
 * meantime coalesces into its latest value. The pushed-out value stays in `previous` for one tick.
 * With `reduced` motion every value swaps in at once and nothing is pushed out.
 */
export class HeldTicker<T> {
  private frame: TickerFrame<T>;
  private lastTick: number;
  private pending: ReturnType<typeof setTimeout> | undefined;
  private settling: ReturnType<typeof setTimeout> | undefined;
  private readonly listeners = new Set<() => void>();

  constructor(
    value: T,
    private readonly same: (a: T, b: T) => boolean,
    private readonly held: (value: T) => boolean,
    private readonly now: () => number = () => Date.now(),
  ) {
    this.frame = { current: value, previous: null, sequence: 0 };
    this.lastTick = now();
  }

  readonly read = (): TickerFrame<T> => this.frame;

  readonly subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };

  /** Shows `value` as soon as the tick and hold allow. */
  push(value: T, reduced: boolean): void {
    this.cancelPending();
    if (this.same(this.frame.current, value)) return;
    const elapsed = this.now() - this.lastTick;
    const wait = reduced ? 0 : Math.max(0, Math.max(this.frame.previous ? WORK_TICK_MS : 0, this.held(value) ? WORK_HOLD_MS : 0) - elapsed);
    if (wait === 0) { this.tick(value, reduced); return; }
    this.pending = setTimeout(() => { this.pending = undefined; this.tick(value, reduced); }, wait);
  }

  /** Cancels the timers; a later `push` starts them again. */
  stop(): void {
    this.cancelPending();
    if (this.settling !== undefined) { clearTimeout(this.settling); this.settling = undefined; }
    if (this.frame.previous) this.set({ ...this.frame, previous: null });
  }

  private cancelPending(): void {
    if (this.pending !== undefined) { clearTimeout(this.pending); this.pending = undefined; }
  }

  private tick(value: T, reduced: boolean): void {
    this.lastTick = this.now();
    if (this.settling !== undefined) { clearTimeout(this.settling); this.settling = undefined; }
    const previous = reduced ? null : this.frame.current;
    this.set({ current: value, previous, sequence: this.frame.sequence + 1 });
    if (previous) {
      this.settling = setTimeout(() => { this.settling = undefined; this.set({ ...this.frame, previous: null }); }, WORK_TICK_MS);
    }
  }

  private set(frame: TickerFrame<T>): void {
    this.frame = frame;
    for (const listener of this.listeners) listener();
  }
}

/** The work status line's ticker: a live status holds; a settled one does not wait for the hold. */
export class StatusTicker extends HeldTicker<WorkStatus> {
  constructor(status: WorkStatus, now?: () => number) {
    super(status, sameStatus, value => value.live, now);
  }
}

/** The ids a list shows, in order, held like a live status so a busy list doesn't reshuffle every update. */
export class HeldIds extends HeldTicker<readonly string[]> {
  constructor(ids: readonly string[], now?: () => number) {
    super(ids, (a, b) => a.length === b.length && a.every((id, index) => id === b[index]), () => true, now);
  }
}
