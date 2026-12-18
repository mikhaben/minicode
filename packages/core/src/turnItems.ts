import { compactionHasMessage } from "./compact";
import { displayPath, pathKey, resolveWorkspacePath } from "./paths";
import { composeToolTitle, editVerb, isAgentTool, isEditTool, isWeakToolTitle } from "./toolCalls";
import { proseSummary } from "./transcript";
import {
  callState,
  subagentFailureSummary,
  workCallKind,
  workStatus,
  workSummaryLine,
  type BackgroundWork,
  type WorkCall,
  type WorkItem,
  type WorkKind,
  type WorkStatus,
} from "./workStatus";

export type TurnToolPreview = {
  readonly kind?: string;
  readonly path?: string;
  readonly fileName?: string;
  readonly query?: string;
  readonly lines?: readonly unknown[];
};

/** A transcript block as the turn rules read it; the desktop's `Block` fits as it is. */
export type TurnItemBlock = {
  readonly id: string;
  readonly role: string;
  readonly text: string;
  readonly streaming?: boolean;
  readonly tool?: {
    readonly title?: string;
    readonly kind?: string;
    readonly status?: string;
    readonly detail?: string;
    readonly preview?: TurnToolPreview;
    /** Left running by the agent when it yielded; the turn waits on it. */
    readonly background?: boolean;
  };
  readonly approval?: { readonly decided?: string };
  /** Mid-turn interjection chrome; system blocks only. */
  readonly interjection?: unknown;
  /** A system row the reader must not miss: an error or an interruption. */
  readonly notice?: string;
  readonly authRequired?: boolean;
  readonly draft?: boolean;
  readonly attachments?: readonly unknown[];
  readonly noteCard?: unknown;
};

export type ToolCallState = "pending" | "accepted" | "rejected";

export type TurnItem<B extends TurnItemBlock = TurnItemBlock> =
  | { type: "block"; block: B }
  | { type: "activity"; blocks: B[] }
  | { type: "subagents"; blocks: B[] };

export function needsApproval(block: TurnItemBlock): boolean {
  return !!block.approval && !block.approval.decided;
}

export function toolCallState(block: TurnItemBlock): ToolCallState {
  return callState({ title: block.tool?.title ?? block.text, status: block.tool?.status, streaming: block.streaming, approval: block.approval });
}

export function toolCallLabel(block: TurnItemBlock, cwd?: string): string {
  const preview = block.tool?.preview;
  const path = preview?.path
    ? displayPath(preview.path, cwd)
    : preview?.fileName;
  return (
    composeToolTitle({
      kind: block.tool?.kind,
      title: block.text || block.tool?.title,
      path,
      query: preview?.query,
      previewKind: preview?.kind,
      cwd,
    }) || "Working"
  );
}

export function isIncompleteTool(
  block: TurnItemBlock,
  label: string,
  state: ToolCallState,
): boolean {
  if (state !== "pending") return false;
  const kind = block.tool?.kind?.toLowerCase();
  if (kind && kind !== "other") return false;
  if (
    block.tool?.preview?.path ||
    block.tool?.preview?.query ||
    block.tool?.preview?.lines?.length
  ) {
    return false;
  }
  return !label || isWeakToolTitle(label);
}

export function isHiddenTool(block: TurnItemBlock): boolean {
  if (block.role !== "tool" && block.role !== "approval") return false;
  // Harnesses also publish todo mutations as ordinary tool calls. The
  // canonical tasks block is the user-facing representation, so keep the
  // provider-internal call out of the activity stack.
  if (block.tool?.kind?.toLowerCase() === "tasks") return true;
  if (
    isEditTool(
      block.tool?.kind,
      block.text || block.tool?.title,
      block.tool?.preview,
    )
  ) {
    return false;
  }
  const state = toolCallState(block);
  return isIncompleteTool(block, toolCallLabel(block), state);
}

/**
 * A system row the reader must not miss — an error, or the note that a quit
 * cut the turn short.
 */
export function isNoticeBlock(block: TurnItemBlock): boolean {
  return (
    block.role === "system" &&
    (!!block.notice || !!block.authRequired)
  );
}

/** Turn chrome the trail absorbed: a status ping, not a notice. */
function isStatusStep(block: TurnItemBlock): boolean {
  return block.role === "system" && !block.interjection;
}

/**
 * Foldable work: tool calls, thinking, and edits. An edit still awaiting
 * approval stays out — you cannot judge a diff you cannot see.
 *
 * A status row ("Advisor reviewed this turn") is turn chrome, not transcript
 * text: it joins the work around it instead of splitting the group. An
 * interjection stays a standalone block while the turn is live — the reader
 * should see it land — and joins the trail only once the turn settles, which
 * is the caller's branch to make. A notice — an error, an interruption — is
 * neither work nor chrome, so it keeps its own row live and settled alike.
 */
export function isActivityBlock(block: TurnItemBlock): boolean {
  if (isThinkingBlock(block)) return true;
  if (block.role === "system") {
    return !block.interjection && !isNoticeBlock(block);
  }
  if (block.role !== "tool" && block.role !== "approval") return false;
  if (
    isEditTool(
      block.tool?.kind,
      block.text || block.tool?.title,
      block.tool?.preview,
    ) &&
    needsApproval(block)
  ) {
    return false;
  }
  return !isHiddenTool(block);
}

/** Reasoning the agent streams while it works. */
export function isThinkingBlock(block: TurnItemBlock): boolean {
  return block.role === "reasoning" && !!block.text.trim();
}

export function isToolBlock(block: TurnItemBlock): boolean {
  return block.role === "tool" || block.role === "approval";
}

/** Assistant prose with something in it. */
export function isProseBlock(block: TurnItemBlock): boolean {
  return block.role === "assistant" && !!block.text.trim();
}

export type ToolCallDisplay = {
  action?: string;
  target?: string;
  fileName: string;
  filePath?: string;
  isFile: boolean;
  /**
   * False when a write preview's own path resolves to a different file than
   * `filePath` - the label showed one file, but the preview would diff
   * another. A row like this must fall back to the plain file control rather
   * than a diff for the wrong file.
   */
  previewMatchesFile: boolean;
};

/**
 * Parses a tool call row's label into the action/target shown on screen, and
 * resolves the file path a click should open. The opened path is always
 * derived from `target` (what the user reads), never from `preview.path` on
 * its own - those two can disagree (e.g. two files sharing a SKILL.md name,
 * one under the project and one under a provider's own skills folder), and
 * opening a path the label never showed is confusing at best.
 */
export function resolveToolCallDisplay(
  label: string,
  preview: TurnToolPreview | undefined,
  cwd: string | undefined,
): ToolCallDisplay {
  const parts = label.match(/^(Read|Find|Skill|List|Edit|Write)\s+(.+)$/);
  const labelVerb = parts?.[1];
  const labelTarget = parts?.[2];
  // A write preview carries the path itself, so edits get the same verb + file
  // chip as reads rather than falling through to a raw label.
  const writeTarget =
    preview?.kind === "write"
      ? preview.path
        ? displayPath(preview.path, cwd)
        : preview.fileName
      : undefined;
  const isFileVerb = (verb: string | undefined) =>
    verb === "Read" || verb === "List" || verb === "Edit" || verb === "Write";
  // A file-verb's captured target is only trustworthy as a path when it
  // looks like one. Harnesses sometimes phrase these in plain English (e.g.
  // "Edit dependency versions"), and treating that phrase itself as a
  // filename both fails to resolve and shoulders out a real path the write
  // preview already has.
  const trustedLabelTarget =
    labelTarget &&
    (!isFileVerb(labelVerb) || !!resolveWorkspacePath(labelTarget, cwd))
      ? labelTarget
      : undefined;
  const action =
    labelVerb ??
    (writeTarget ? editVerb(label) : undefined) ??
    (/^read$/i.test(label.trim()) && (preview?.path || preview?.fileName)
      ? "Read"
      : /^find$/i.test(label.trim()) && preview?.query
        ? "Find"
        : /^list$/i.test(label.trim()) && (preview?.path || preview?.fileName)
          ? "List"
          : /^skill$/i.test(label.trim())
            ? "Skill"
            : undefined);
  const target =
    trustedLabelTarget ??
    writeTarget ??
    (action === "Read" ||
    action === "List" ||
    action === "Edit" ||
    action === "Write"
      ? preview?.path
        ? displayPath(preview.path, cwd)
        : preview?.fileName
      : action === "Find"
        ? preview?.query
        : undefined);
  if (!action || !target) {
    return { fileName: "file", isFile: false, previewMatchesFile: true };
  }
  const isFile = action !== "Find" && action !== "Skill";
  const fileName =
    preview?.fileName ||
    target
      .replace(/[/\\]+$/, "")
      .split(/[/\\]/)
      .filter(Boolean)
      .pop() ||
    "file";
  // Resolve from `target`, not `preview.path`, so the file that opens always
  // matches the path the row displays.
  const filePath = resolveWorkspacePath(target, cwd);
  // A write preview's own path can still disagree with `target` (e.g. two
  // files sharing a SKILL.md name). When it does, the preview would render a
  // diff for a file other than the one the row opens, so callers must not
  // show it as this row's diff.
  const hasWritePreviewPath = preview?.kind === "write" && !!preview.path;
  const previewPath = hasWritePreviewPath
    ? resolveWorkspacePath(displayPath(preview.path as string, cwd), cwd)
    : undefined;
  // A write preview with a path that failed to resolve, or a target that
  // failed to resolve, is not a confirmed match - it is unknown, and an
  // unknown match must not render as if it were one. Only "no write preview
  // path at all" defaults to true, since there is then nothing to disagree.
  const previewMatchesFile = !hasWritePreviewPath
    ? true
    : !!previewPath && !!filePath && pathKey(previewPath) === pathKey(filePath);
  return { action, target, fileName, filePath, isFile, previewMatchesFile };
}

/**
 * Fold contiguous runs of tool calls and reasoning into activity groups.
 * Assistant prose always stands on its own, including progress updates between
 * groups, so the readable transcript never disappears into activity chrome.
 *
 * A settled turn puts every kind of process into the trail: interjections and
 * delegated runs, which keep their own rows while the turn is live so the
 * reader sees them land and knows where to watch, fold in once there is
 * nothing left to watch — what remains is the prompt, the work, and the answer.
 */
export function groupTurnItems<B extends TurnItemBlock>(
  blocks: B[],
  options?: { settled?: boolean },
): TurnItem<B>[] {
  const settled = options?.settled ?? false;
  const visible = withoutSupersededInitialThinking(
    blocks.filter(
      (block) => !isIgnoredTurnBlock(block) && !isHiddenTool(block),
    ),
  );
  const items: TurnItem<B>[] = [];
  let activity: B[] = [];
  const flush = () => {
    if (activity.length > 0) {
      items.push({ type: "activity", blocks: activity });
    }
    activity = [];
  };
  visible.forEach((block) => {
    // Delegated runs keep their own rows, live or settled: each is an agent
    // signed like the model, where the user goes to watch it and later to
    // open its thread, so it stays put while the trail around it folds.
    if (isSubagentBlock(block)) {
      flush();
      const last = items[items.length - 1];
      if (last?.type === "subagents") last.blocks.push(block);
      else items.push({ type: "subagents", blocks: [block] });
      return;
    }
    if (isActivityBlock(block) || (settled && !!block.interjection)) {
      activity.push(block);
      return;
    }
    flush();
    items.push({ type: "block", block });
  });
  flush();
  return items;
}

/**
 * A compaction turn's items around its line, which stands for the bare `/compact` block and the
 * status rows reporting it. Notices and anything else the harness wrote keep their rows.
 */
export function compactionTurnItems<B extends TurnItemBlock>(items: TurnItem<B>[]): TurnItem<B>[] {
  return items.flatMap((item): TurnItem<B>[] => {
    if (item.type === "block")
      return item.block.role === "user" && !compactionHasMessage(item.block) ? [] : [item];
    if (item.type !== "activity") return [item];
    const blocks = item.blocks.filter((block) => !isStatusStep(block));
    return blocks.length ? [{ type: "activity", blocks }] : [];
  });
}

/**
 * Some harnesses publish private reasoning before their first assistant text.
 * Keep it around only while that text has not arrived; if a tool starts first,
 * the reasoning belongs to that activity group and remains visible there.
 */
function withoutSupersededInitialThinking<B extends TurnItemBlock>(blocks: B[]): B[] {
  let start = 0;
  while (
    start < blocks.length &&
    (blocks[start].role === "user" || blocks[start].role === "system")
  ) {
    start += 1;
  }

  let end = start;
  while (end < blocks.length && isThinkingBlock(blocks[end])) end += 1;
  if (end === start) return blocks;

  const following = blocks.slice(end);
  const proseIndex = following.findIndex(isProseBlock);
  if (proseIndex < 0) return blocks;
  const toolIndex = following.findIndex(isToolBlock);
  if (toolIndex >= 0 && toolIndex < proseIndex) return blocks;

  return [...blocks.slice(0, start), ...blocks.slice(end)];
}

/** The leading reasoning-only activity shown before the first response arrives. */
export function initialThinkingIndex(items: readonly TurnItem[]): number {
  for (let index = 0; index < items.length; index += 1) {
    const item = items[index];
    if (
      item.type === "block" &&
      (item.block.role === "user" || item.block.role === "system")
    ) {
      continue;
    }
    if (
      item.type === "activity" &&
      item.blocks.length > 0 &&
      item.blocks.every(isThinkingBlock)
    ) {
      return index;
    }
    return -1;
  }
  return -1;
}

function isIgnoredTurnBlock(block: TurnItemBlock): boolean {
  // Keep thinking as a step in the group, so a long think does not read as
  // the agent having stalled.
  if (block.role === "reasoning") return !block.text.trim();
  return block.role === "assistant" && !block.text.trim();
}

/**
 * The activity group a settled turn hangs its "Worked for" line on: the last
 * one, which sits right above the final answer.
 */
export function lastActivityIndex(items: readonly TurnItem[]): number {
  for (let index = items.length - 1; index >= 0; index -= 1) {
    if (items[index].type === "activity") return index;
  }
  return -1;
}

/** True while a tool in this turn is still running or waiting on the user. */
export function activityStillRunning(blocks: readonly TurnItemBlock[]): boolean {
  return blocks.some(
    (block) =>
      (isToolBlock(block) &&
        !isHiddenTool(block) &&
        toolCallState(block) === "pending") ||
      needsApproval(block),
  );
}

/**
 * A delegated run: the tool call that spawned a subagent. One still waiting on
 * you is not one yet — it stays in the work trail with the other calls.
 */
export function isSubagentBlock(block: TurnItemBlock): boolean {
  return (
    isToolBlock(block) &&
    !needsApproval(block) &&
    isAgentTool(block.tool?.kind, block.text || block.tool?.title)
  );
}

/**
 * What a run of tool calls was for. Reads and searches are one thing — looking
 * around — so a grep followed by the file it turned up stays one group.
 */
export type ActivityWorkKind = WorkKind;

/** A work kind, or a group the agent only narrated: a thought, or a note. */
export type ActivityPhaseKind = ActivityWorkKind | "think" | "note";

/**
 * One chunk of a turn: the line the agent wrote before it started ("now I need
 * to find the theme provider"), and the calls that line introduced.
 */
export type ActivityPhase<B extends TurnItemBlock = TurnItemBlock> = {
  id: string;
  kind: ActivityPhaseKind;
  /** The agent's own words for this run, when it wrote some. */
  headline?: B;
  steps: B[];
};

/** Ties break towards the kind that changed the most: an edit outranks a read. */
const WORK_KIND_ORDER: ActivityWorkKind[] = [
  "edit",
  "run",
  "agent",
  "research",
  "other",
];

export function toolCategory(block: TurnItemBlock): ActivityWorkKind {
  return workCallKind(workCallOf(block));
}

/** A tool or approval block as the shared status reads it. */
export function workCallOf(block: TurnItemBlock): WorkCall {
  return {
    title: block.text || block.tool?.title || "",
    kind: block.tool?.kind,
    status: block.tool?.status,
    preview: block.tool?.preview,
    background: block.tool?.background,
    streaming: block.streaming,
    approval: block.approval,
  };
}

/**
 * A block as the shared work status and summary read it (`workStatus`). The provider's
 * todo call stays out, as the trail hides it.
 */
export function workItemOf(block: TurnItemBlock): WorkItem {
  const id = block.id;
  if (isThinkingBlock(block)) return { id, type: "thought" };
  if (isProseBlock(block)) return { id, type: "prose" };
  if (block.role === "system") {
    return { id, type: block.interjection ? "note" : "status" };
  }
  if (isToolBlock(block) && block.tool?.kind?.toLowerCase() !== "tasks") {
    return { id, type: "call", call: workCallOf(block) };
  }
  return { id, type: "other" };
}

/**
 * Splits a turn's activity into labelled groups. Only the agent saying what it
 * is about to do starts a new one: a run of work is one group however many
 * shapes it takes, so a read, two edits and a test run read as one thing done
 * rather than three rows of chrome.
 */
export function buildActivityPhases<B extends TurnItemBlock>(blocks: readonly B[]): ActivityPhase<B>[] {
  const phases: ActivityPhase<B>[] = [];
  let current: ActivityPhase<B> | undefined;
  const counts = new Map<ActivityWorkKind, number>();

  const open = (kind: ActivityPhaseKind, headline?: B) => {
    current = { id: headline?.id ?? "", kind, headline, steps: [] };
    counts.clear();
    phases.push(current);
    return current;
  };

  for (const block of blocks) {
    // Reasoning is a step, never a header. The agent's own words title a
    // group; the thinking behind them belongs inside it, where it reads as
    // working out rather than as another thing the agent said.
    if (isThinkingBlock(block)) {
      if (!current) current = open("think");
      current.steps.push(block);
      if (!current.id) current.id = block.id;
      continue;
    }
    if (isProseBlock(block)) {
      const narrating = current?.kind === "think" || current?.kind === "note";
      // A line after work has started is the title of what comes next, not a
      // footnote to what just happened.
      if (!current || !narrating) {
        current = open("note", block);
      } else if (!current.headline) {
        // A group that opened on a thought takes the agent's words as its
        // title, keeping the id it already has so the group is not remounted.
        current.headline = block;
        current.kind = "note";
      } else {
        current.steps.push(block);
      }
      continue;
    }
    // Status rows and interjections are steps, never headlines: a note the
    // turn absorbed joins the group it landed in rather than titling one.
    if (block.role === "system") {
      if (!current) current = open("note");
      current.steps.push(block);
      if (!current.id) current.id = block.id;
      continue;
    }
    if (!current) current = open(toolCategory(block));
    current.steps.push(block);
    if (isToolBlock(block)) {
      const kind = toolCategory(block);
      counts.set(kind, (counts.get(kind) ?? 0) + 1);
      current.kind = dominantCountedWorkKind(counts) ?? current.kind;
    }
    if (!current.id) current.id = block.id;
  }

  return phases;
}

function dominantCountedWorkKind(
  counts: ReadonlyMap<ActivityWorkKind, number>,
): ActivityWorkKind | undefined {
  let best: ActivityWorkKind | undefined;
  for (const kind of WORK_KIND_ORDER) {
    const count = counts.get(kind) ?? 0;
    if (count > 0 && (!best || count > (counts.get(best) ?? 0))) best = kind;
  }
  return best;
}

/**
 * The group's header: the agent's own line if it wrote one, otherwise what the
 * calls add up to.
 */
export function activityPhaseTitle(phase: ActivityPhase, live = false): string {
  const items = phase.steps.map(workItemOf);
  const failure = subagentFailureSummary(items);
  if (failure) return failure;
  if (phase.headline) {
    const summary = proseSummary(phase.headline.text);
    if (summary) return summary;
    return phase.headline.role === "reasoning" ? "Thinking" : "Working";
  }
  return workSummaryLine(items, live);
}

const settledStatus = new WeakMap<readonly TurnItemBlock[], WorkStatus>();

/**
 * The status line for a turn: what the agent is doing now in a few fixed
 * words, or once settled what the turn added up to (`workStatus`).
 * A settled turn's line is kept per turn array, which the turn cache keeps
 * stable while the turn is unchanged.
 */
export function turnWorkStatus(
  turn: readonly TurnItemBlock[],
  options: { live: boolean; question?: boolean; background?: BackgroundWork },
): WorkStatus {
  if (options.live) return workStatus(turn.map(workItemOf), options);
  let status = settledStatus.get(turn);
  if (!status) {
    status = workStatus(turn.map(workItemOf), options);
    settledStatus.set(turn, status);
  }
  return status;
}
