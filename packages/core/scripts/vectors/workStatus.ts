import type { Block, Wake } from "@minicode/protocol";
import { backgroundWaitStatus, wakeLine, workItemsOfBlocks, workStatus, workSummaryLine, type BackgroundWork } from "../../src/workStatus";

const vectorFile = (cases: { input: unknown; output: unknown }[]) => `${JSON.stringify(cases, null, 2)}\n`;

const WORK_BLOCKS: { name: string; blocks: Block[]; question?: boolean; background?: BackgroundWork }[] = [
  { name: "nothing", blocks: [] },
  { name: "status rows only", blocks: [{ id: "s", role: "system", text: "Model changed" }] },
  { name: "notes", blocks: [{ id: "n1", role: "system", text: "Also", interjection: { customType: "review" } }, { id: "n2", role: "system", text: "And", interjection: { customType: "review", severity: "nit" } }] },
  { name: "thoughts rotate", blocks: [{ id: "r1", role: "reasoning", text: "a" }, { id: "p1", role: "assistant", text: "b" }, { id: "r2", role: "reasoning", text: "c" }, { id: "e", role: "reasoning", text: " " }] },
  { name: "reads, edits and runs", blocks: [
    { id: "t1", role: "tool", title: "Read", kind: "read", preview: { kind: "read", path: "/w/src/a.ts" } },
    { id: "t2", role: "tool", title: "Read", kind: "read", preview: { kind: "read", path: "/w/src/a.ts" } },
    { id: "t3", role: "tool", title: "Edit", kind: "edit", preview: { kind: "write", path: "/w/src/b.ts/" } },
    { id: "t4", role: "tool", title: "Bash", kind: "execute", status: "completed", preview: { kind: "shell", command: "pnpm test" } },
    { id: "t5", role: "tool", title: "Bash", kind: "execute", status: "in_progress" },
  ] },
  { name: "searches and files", blocks: [
    { id: "t1", role: "tool", title: "Grep", kind: "search", preview: { kind: "search", query: "foo" } },
    { id: "t2", role: "tool", title: "Read", kind: "read", preview: { kind: "read", fileName: "c.md" } },
    { id: "t3", role: "tool", title: "Read", kind: "read", preview: { kind: "read", path: "d.md" } },
    { id: "t4", role: "tool", title: "Find files", kind: "other" },
  ] },
  { name: "only a search", blocks: [{ id: "t1", role: "tool", title: "Glob", kind: "search" }] },
  { name: "edits by label", blocks: [{ id: "t1", role: "tool", title: "Write src/x.ts", kind: "other" }, { id: "t2", role: "tool", title: "Editor", kind: "other" }, { id: "t3", role: "tool", title: "Edit two.ts", kind: "other" }] },
  { name: "agents and failures", blocks: [
    { id: "t1", role: "tool", title: "Task: review", kind: "task", status: "failed" },
    { id: "t2", role: "tool", title: "Task: fix", kind: "task", status: "completed" },
  ] },
  { name: "two failed agents", blocks: [{ id: "t1", role: "tool", title: "Task: a", kind: "task", status: "failed" }, { id: "t2", role: "tool", title: "Agent", kind: "agent", status: "error" }] },
  { name: "background commands", blocks: [
    { id: "t1", role: "tool", title: "Bash", kind: "execute", background: true, status: "in_progress" },
    { id: "t2", role: "tool", title: "Bash", kind: "execute", background: true, status: "completed" },
  ] },
  { name: "finished in background", blocks: [{ id: "t1", role: "tool", title: "Bash", kind: "execute", background: true, status: "completed" }] },
  { name: "an approval waits", blocks: [{ id: "t1", role: "tool", title: "Bash", kind: "execute", approval: { requestId: "r" } }, { id: "p", role: "assistant", text: "x" }] },
  { name: "a decided approval block", blocks: [{ id: "a", role: "approval", text: "Run it", requestId: "r", decided: "allow" }] },
  { name: "the todo call stays hidden", blocks: [{ id: "t1", role: "tool", title: "TodoWrite", kind: "Tasks" }] },
  { name: "a question", blocks: [{ id: "p", role: "assistant", text: "x" }], question: true },
  { name: "thinking over background", blocks: [{ id: "p", role: "assistant", text: "x" }], background: { tasks: ["pnpm dev"] } },
  { name: "a count of background agents", blocks: [], background: { tasks: 3, agents: 5 } },
  { name: "other tools", blocks: [{ id: "t1", role: "tool", title: "mcp__x__y", kind: "other" }, { id: "t2", role: "tool", title: "mcp__x__z", kind: "other", status: "weird" }] },
  { name: "a skill", blocks: [{ id: "t1", role: "tool", title: "Skill", kind: "skill" }] },
  { name: "an active wait after prose", blocks: [
    { id: "p", role: "assistant", text: "I'll check back when the tests finish." },
    { id: "w", role: "tool", title: "Wait", kind: "wait", status: "in_progress" },
  ] },
  { name: "an ended wait with no further activity", blocks: [
    { id: "w", role: "tool", title: "Wait", kind: "wait", status: "completed" },
  ] },
  { name: "a wait followed by a new tool", blocks: [
    { id: "w", role: "tool", title: "Wait", kind: "wait", status: "in_progress" },
    { id: "r", role: "tool", title: "Read a.ts", kind: "read", status: "in_progress" },
  ] },
  { name: "a cancelled wait with background work", blocks: [
    { id: "w", role: "tool", title: "Wait for subagent", kind: "wait", status: "cancelled" },
  ], background: { tasks: ["Review"], agents: 1 } },
];
const BACKGROUND_WORK: BackgroundWork[] = [
  { tasks: ["pnpm dev"] }, { tasks: ["a", "b"] }, { tasks: ["Review", "pnpm dev"], agents: 1 }, { tasks: ["Review"], agents: 1 },
  { tasks: ["A", "B"], agents: 2 }, { tasks: 3 }, { tasks: 2, agents: 9 }, { tasks: 1, agents: 1 },
];
const WAKES: Wake[] = [
  { reason: "background" }, { reason: "background", summary: "  Tests failed\nmore  " }, { reason: "background", summary: "   " },
  { reason: "fallback", summary: "Opus failed; Sonnet took over" }, { reason: "fallback" }, { reason: "harness", summary: "x" },
];

export const WORK_STATUS_VECTORS: Record<string, () => string> = {
  "work-status/status": () =>
    vectorFile(WORK_BLOCKS.map((input) => {
      const items = workItemsOfBlocks(input.blocks);
      return {
        input,
        output: {
          summary: workSummaryLine(items),
          liveSummary: workSummaryLine(items, true),
          settled: workStatus(items, { live: false }),
          live: workStatus(items, { live: true, question: !!input.question, ...(input.background ? { background: input.background } : {}) }),
        },
      };
    })),
  "work-status/background": () =>
    vectorFile(BACKGROUND_WORK.map((work) => ({ input: work, output: backgroundWaitStatus(work) }))),
  "work-status/wake": () =>
    vectorFile(WAKES.map((wake) => ({ input: wake, output: wakeLine(wake) }))),
};
