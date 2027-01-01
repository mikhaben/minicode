import { isKnownBlock, type AgentStep, type Block, type HostSession, type NativeAgent, type ToolBlock } from "@minicode/protocol";
import { AGENT_DONE } from "./agentRows";
import { projectMascot } from "./mascots";
import { nativeAgentStatus } from "./nativeAgents";
import { subagentBrief, subagentName } from "./subagents";
import { builtinSubagents, callState, workStatus, type SubagentStep, type WorkItem, type WorkStatus } from "./workStatus";

/**
 * A harness's own subagent run (Claude Code's Task and the like), from the tool call that spawned
 * it: `id` is the native agent's id, or a tool-only run's block id; `blockId` links its trail;
 * `name` is its row title and `brief` what it was asked; `model` the
 * id the harness reported; `report` what it handed back once it ended. `working` only while the
 * native execution says it runs, or the shared tool-call rule when no native record exists.
 * `startedAt` is the native execution's start, or its initiating turn's start.
 */
export type BuiltinRun = {
  id: string; name: string; brief: string; model?: string; mascot: string;
  state: "working" | "done" | "failed" | "stopped";
  status: WorkStatus; tag?: string; report?: string; startedAt?: number; native?: NativeAgent; blockId?: string;
};

function stepOf(block: Block): SubagentStep {
  if (!isKnownBlock(block)) return { id: block.id, type: "other" };
  if (block.role === "user" && !block.draft && block.startedAt != null) return { id: block.id, type: "turn" };
  if (block.role === "tool") return { id: block.id, type: "call", call: block };
  return { id: block.id, type: "other" };
}

function stepItem(step: AgentStep): WorkItem {
  switch (step.kind) {
    case "tool": return { id: step.id, type: "call", call: { title: step.text, kind: step.toolKind ?? null, status: step.status ?? null, preview: step.preview ?? null } };
    case "reasoning": return { id: step.id, type: step.text.trim() ? "thought" : "other" };
    case "message": return { id: step.id, type: step.text.trim() ? "prose" : "other" };
    default: return { id: step.id, type: "other" };
  }
}

const runBrief = (block: ToolBlock): string => block.agentRun?.prompt?.trim() || subagentBrief(block.agentRun?.name?.trim() || block.title);

const still = (key: string, label: string): WorkStatus => ({ key, label, live: false, wave: false });

/**
 * A working run's words come from its own steps, keyed by the words so its row rolls only when
 * they change (D108), as a running Minicode agent's row does.
 */
function runStatus(state: BuiltinRun["state"], steps: readonly AgentStep[]): WorkStatus {
  switch (state) {
    case "working": { const status = workStatus(steps.map(stepItem), { live: true }); return { ...status, key: status.label }; }
    case "failed": return still("failed", "Failed");
    case "stopped": return still("stopped", "Stopped");
    case "done": return still("done", AGENT_DONE);
  }
}

function nativeRun(agent: NativeAgent, block?: ToolBlock, turnStart?: number): BuiltinRun {
  const execution = agent.execution;
  const state: BuiltinRun["state"] = execution?.state === "running" || execution?.state === "starting" || execution?.state === "waiting" ? "working"
    : execution?.state === "settled" ? "done" : execution?.state === "failed" ? "failed" : "stopped";
  const startedAt = execution?.startedAt ?? turnStart;
  const status = nativeAgentStatus(agent);
  const words = status.kind === "running" ? runStatus("working", block?.agentRun?.steps ?? []) : still(status.kind === "waiting" ? "needs" : status.kind, status.label);
  return {
    id: agent.id, ...(block ? { blockId: block.id } : {}), native: agent, name: agent.name, mascot: projectMascot(agent.name).name,
    brief: block ? runBrief(block) : "",
    model: agent.model ?? block?.agentRun?.model ?? undefined, state, status: status.failed ? { ...words, key: "failed" } : words,
    ...(status.kind === "running" && status.tag ? { tag: status.tag } : {}),
    ...(startedAt == null ? {} : { startedAt }),
    ...(block?.detail?.trim() && (state === "done" || state === "failed") ? { report: block.detail.trim() } : {}),
  };
}

/** The last of `runs` that spawned `agent`, by the daemon's source-call linkage. */
function spawningBlock(runs: readonly Block[], agent: NativeAgent): Block | undefined {
  for (let index = runs.length - 1; index >= 0; index--) {
    const block = runs[index]!;
    if (isKnownBlock(block) && block.role === "tool" && !!block.callId && agent.sourceCallIds?.includes(block.callId)) return block;
  }
  return undefined;
}

const NONE: readonly BuiltinRun[] = [];
const ofSession = new WeakMap<HostSession, readonly BuiltinRun[]>();

/**
 * The session's built-in runs in transcript order, once per session snapshot. A native agent whose
 * spawning tool row is gone (an edit removed it) still gets its run, after the linked ones.
 */
export function builtinRunsOf(value: HostSession): readonly BuiltinRun[] {
  const known = ofSession.get(value);
  if (known) return known;
  const { session } = value;
  const blocks = session.blocks ?? [];
  const background = session.backgroundTasks ?? [];
  const working = value.status === "running" || !!session.busy || background.length > 0;
  const { runs, live } = builtinSubagents(blocks, stepOf, working, background);
  const nativeByBlock = new Map<string, NativeAgent[]>();
  const linked = new Set<string>();
  for (const agent of session.nativeAgents ?? []) {
    const block = spawningBlock(runs, agent);
    if (block) {
      nativeByBlock.set(block.id, [...nativeByBlock.get(block.id) ?? [], agent]);
      linked.add(agent.id);
    }
  }
  let result = NONE;
  if (runs.length) {
    const ids = new Set(runs.map(block => block.id));
    const starts = new Map<string, number>();
    let start: number | undefined;
    for (const block of blocks) {
      if (isKnownBlock(block) && block.role === "user" && !block.draft && block.startedAt != null) start = block.startedAt;
      else if (ids.has(block.id) && start !== undefined) starts.set(block.id, start);
    }
    result = runs.flatMap(block => {
      if (!isKnownBlock(block) || block.role !== "tool") return [];
      const native = nativeByBlock.get(block.id);
      if (native) return native.map(agent => nativeRun(agent, block, starts.get(block.id)));
      const restartOfAShownAgent = !!block.callId && (session.nativeAgents ?? []).some(agent => linked.has(agent.id) && !!agent.sourceCallIds?.includes(block.callId!));
      if (restartOfAShownAgent) return [];
      const label = block.agentRun?.name?.trim() || block.title;
      const name = subagentName(label);
      const outcome = callState(block);
      const state: BuiltinRun["state"] = live.has(block.id) ? "working" : outcome === "rejected" ? "failed" : outcome === "pending" ? "stopped" : "done";
      const report = state === "done" || state === "failed" ? block.detail?.trim() : undefined;
      const model = block.agentRun?.model ?? undefined;
      const startedAt = starts.get(block.id);
      const status = runStatus(state, block.agentRun?.steps ?? []);
      return [{
        id: block.id, name, brief: runBrief(block), mascot: projectMascot(name).name, state, status,
        ...(model ? { model } : {}), ...(report ? { report } : {}), ...(startedAt === undefined ? {} : { startedAt }),
      }];
    });
  }
  const detached = session.nativeAgents?.filter(agent => !linked.has(agent.id)) ?? [];
  if (detached.length) result = [...result, ...detached.map(agent => nativeRun(agent))];
  ofSession.set(value, result);
  return result;
}

/** Structural equality of two wire values, an absent key equal to an undefined one. */
function sameJson(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (typeof a !== "object" || typeof b !== "object" || a === null || b === null) return false;
  if (Array.isArray(a)) return Array.isArray(b) && a.length === b.length && a.every((item, index) => sameJson(item, b[index]));
  if (Array.isArray(b)) return false;
  const left = a as Record<string, unknown>, right = b as Record<string, unknown>;
  const keys = Object.keys(left).filter(key => left[key] !== undefined);
  return keys.length === Object.keys(right).filter(key => right[key] !== undefined).length && keys.every(key => sameJson(left[key], right[key]));
}

/** Whether two reads of one run would render the same. */
export function sameBuiltinRun(a: BuiltinRun, b: BuiltinRun): boolean {
  return a.id === b.id && a.name === b.name && a.brief === b.brief && a.model === b.model && a.mascot === b.mascot && a.state === b.state
    && a.status.key === b.status.key && a.status.label === b.status.label && a.tag === b.tag && a.report === b.report && a.startedAt === b.startedAt
    && a.blockId === b.blockId && sameJson(a.native, b.native);
}

/**
 * A reader of a session's built-in runs that hands back the run objects, and the list, of its
 * previous read while they are unchanged, so a streaming delta re-renders no run row.
 */
export function builtinRunsReader(): (value: HostSession | undefined) => readonly BuiltinRun[] {
  let previous = NONE;
  return value => {
    const next = value ? builtinRunsOf(value) : NONE;
    const byId = new Map(previous.map(run => [run.id, run]));
    const kept = next.map(run => { const old = byId.get(run.id); return old && sameBuiltinRun(old, run) ? old : run; });
    if (kept.length !== previous.length || kept.some((run, index) => run !== previous[index])) previous = kept;
    return previous;
  };
}

export function builtinFailureReason(run: BuiltinRun): string | undefined {
  const operation = run.native?.lastOperation;
  const refusal = operation?.admission === "refused" ? operation.reason : undefined;
  return refusal ?? run.report;
}
