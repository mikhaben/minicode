import type { HostSessionSummary } from "@minicode/protocol";
import { aggregateRowStatus } from "../../src/agents";

type AggregateInput = { name: string; own: Partial<HostSessionSummary>; other: Partial<HostSessionSummary>; extra: string[]; child?: Partial<HostSessionSummary> };

const INPUTS: AggregateInput[] = [
  { name: "an unrelated wait does not lift an ordinary root", own: {}, other: { needsInput: true }, extra: [] },
  { name: "an Operator's watched conversation lifts its idle row", own: {}, other: { needsInput: true }, extra: ["other"] },
  { name: "a watched wait wins over the Operator's running turn", own: { status: "running" }, other: { needsInput: true }, extra: ["other"] },
  { name: "a watched sending session counts as working", own: { sending: true }, other: { sending: true }, extra: ["other"] },
  { name: "own sending wins over watched background commands", own: { sending: true }, other: { backgroundTasks: 1 }, extra: ["other"] },
  { name: "watched background commands lift an idle Operator", own: {}, other: { backgroundTasks: 1 }, extra: ["other"] },
  { name: "watched background agents count as working", own: {}, other: { backgroundAgents: 1 }, extra: ["other"] },
  { name: "a failed watched session does not lift its Operator", own: {}, other: { latestTurn: { runId: "r", state: "failed" } }, extra: ["other"] },
  { name: "a descendant wait lifts its parent without an Operator watch", own: {}, other: { parentSessionId: "root", needsInput: true }, extra: [] },
  { name: "a duplicate descendant watch counts only once", own: {}, other: { parentSessionId: "root", needsInput: true }, extra: ["other", "other", "root", "missing"] },
  { name: "a settled watch preserves the root's unseen turn", own: { updatedAt: 200, seenAt: 100, latestTurn: { runId: "r", state: "settled" } }, other: {}, extra: ["other"] },
  { name: "a descendant of an unrelated watched session is not a descendant of the Operator", own: {}, other: {}, extra: ["other"] },
  { name: "an idle parent whose agent runs reads working", own: {}, other: {}, extra: [], child: { status: "running" } },
  { name: "a parent in its Undo window whose agent runs reads working", own: { sending: true }, other: {}, extra: [], child: { status: "running" } },
  { name: "a parent in its Undo window whose agent's own subagents run reads working", own: { sending: true }, other: {}, extra: [], child: { backgroundAgents: 2 } },
  { name: "a parent in its Undo window whose agents are idle reads sending", own: { sending: true }, other: {}, extra: [], child: {} },
];

function row(id: string, patch: Partial<HostSessionSummary>): HostSessionSummary {
  return {
    id, projectId: "p1", cwd: "/tmp/project-a", harness: "codex", model: "gpt-5",
    runtimeMode: "supervised", title: `codex · ${id}`, status: "idle", revision: 1,
    createdAt: 1, updatedAt: 100, ...patch,
  };
}

export const AGGREGATE_VECTORS = {
  "agents/aggregate-row-status": () => `${JSON.stringify(INPUTS.map(({ name, own, other, extra, child }) => {
    const children = child ? [row("child", { parentSessionId: "root", ...child })] : [];
    const input = { name, rootId: "root", extra, rows: [row("root", own), row("other", other), row("unrelated-child", { parentSessionId: "other", needsInput: true }), ...children] };
    return { input, output: aggregateRowStatus(input.rows, input.rootId, input.extra) };
  }), null, 2)}\n`,
};
