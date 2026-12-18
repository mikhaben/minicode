import type { Block } from "@minicode/protocol";
import {
  activityPhaseTitle,
  activityStillRunning,
  buildActivityPhases,
  compactionTurnItems,
  groupTurnItems,
  initialThinkingIndex,
  isHiddenTool,
  isSubagentBlock,
  lastActivityIndex,
  resolveToolCallDisplay,
  toolCallLabel,
  toolCallState,
  toolCategory,
  turnWorkStatus,
  type TurnItem,
  type TurnItemBlock,
} from "../../src/turnItems";

const vectorFile = (cases: { input: unknown; output: unknown }[]) => `${JSON.stringify(cases, null, 2)}\n`;

/** The fields of the desktop's `mapBlock` (apps/minicode-pc backendSessionState.ts) the turn rules read. */
function turnItemBlock(block: Block): TurnItemBlock {
  const decided = (value: string | null | undefined) =>
    value == null ? undefined : value === "allow" || value === "deny" ? value : "cancelled";
  const base = { id: block.id, role: block.role, text: "text" in block && typeof block.text === "string" ? block.text : "" };
  switch (block.role) {
    case "user": return { ...base, draft: block.draft, attachments: block.attachments ?? undefined, noteCard: block.noteCard ?? undefined };
    case "assistant": case "reasoning": return { ...base, streaming: block.streaming };
    case "tool": return { ...base, text: block.title, streaming: block.streaming,
      tool: { title: block.title, kind: block.kind ?? undefined, status: block.status ?? undefined, detail: block.detail ?? undefined, background: block.background,
        preview: block.preview && block.preview.kind !== "unknown" ? { kind: block.preview.kind, path: block.preview.path ?? undefined, fileName: block.preview.fileName ?? undefined, query: block.preview.query ?? undefined, lines: block.preview.lines ?? undefined } : undefined },
      approval: block.approval ? { decided: decided(block.approval.decided) } : undefined };
    case "approval": return { ...base, approval: { decided: decided(block.decided) } };
    case "system": return { ...base, notice: block.notice === "error" || block.notice === "interrupt" ? block.notice : undefined, authRequired: block.authRequired, interjection: block.interjection ?? undefined };
    default: return base;
  }
}
const itemShape = (item: TurnItem) => ({ type: item.type, ids: item.type === "block" ? [item.block.id] : item.blocks.map((block) => block.id) });
const ids = (blocks: readonly TurnItemBlock[]) => blocks.map((block) => block.id);

const tool = (id: string, title: string, kind: string, extra: Partial<Extract<Block, { role: "tool" }>> = {}): Block => ({ id, role: "tool", title, kind, status: "completed", ...extra });
const prompt: Block = { id: "u", role: "user", text: "Fix the theme" };
const TURN_BLOCKS: { name: string; blocks: Block[]; settled: boolean }[] = [
  { name: "prose splits work into separate activity groups", settled: true, blocks: [
    prompt,
    { id: "r1", role: "reasoning", text: "Where is the theme?" },
    tool("t1", "Grep", "search", { preview: { kind: "search", query: "ThemeProvider" } }),
    tool("t2", "Read", "read", { preview: { kind: "read", path: "/w/src/theme.ts" } }),
    { id: "a1", role: "assistant", text: "Found it in `theme.ts`; now the fix." },
    tool("t3", "Edit", "edit", { preview: { kind: "write", path: "/w/src/theme.ts" } }),
    tool("t4", "Bash", "execute", { preview: { kind: "shell", command: "pnpm test" } }),
    { id: "a2", role: "assistant", text: "Fixed and tested." },
  ] },
  { name: "opening thoughts give way to the first words", settled: false, blocks: [
    prompt, { id: "r1", role: "reasoning", text: "Thinking it over" }, { id: "a1", role: "assistant", text: "Here is the plan.", streaming: true },
  ] },
  { name: "opening thoughts stay when a tool starts first", settled: false, blocks: [
    prompt, { id: "r1", role: "reasoning", text: "Look first" }, tool("t1", "Read", "read", { preview: { kind: "read", path: "/w/a.ts" } }), { id: "a1", role: "assistant", text: "Read it." },
  ] },
  { name: "only thinking so far", settled: false, blocks: [
    prompt, { id: "s", role: "system", text: "Model changed" }, { id: "r1", role: "reasoning", text: "Hmm", streaming: true },
  ] },
  { name: "an interjection stands alone while live", settled: false, blocks: [
    prompt, tool("t1", "Read", "read", { preview: { kind: "read", path: "/w/a.ts" } }), { id: "i", role: "system", text: "Advisor: check b.ts", interjection: { customType: "advisor" } }, { id: "a1", role: "assistant", text: "Checking b.ts too." },
  ] },
  { name: "an interjection joins the trail once settled", settled: true, blocks: [
    prompt, tool("t1", "Read", "read", { preview: { kind: "read", path: "/w/a.ts" } }), { id: "i", role: "system", text: "Advisor: check b.ts", interjection: { customType: "advisor" } }, { id: "a1", role: "assistant", text: "Checked both." },
  ] },
  { name: "notices keep their rows and a reset note is a status ping", settled: true, blocks: [
    prompt, tool("t1", "Bash", "execute"), { id: "e", role: "system", text: "Rate limited", notice: "error" }, { id: "x", role: "system", text: "Context reset", notice: "reset" },
    { id: "auth", role: "system", text: "Sign in again", authRequired: true }, { id: "a1", role: "assistant", text: "Stopped." },
  ] },
  { name: "delegated runs group apart from the trail, unless one waits on you", settled: false, blocks: [
    prompt, tool("t1", "Read", "read", { preview: { kind: "read", path: "/w/a.ts" } }),
    tool("g1", "Task: review the change", "task", { status: "in_progress" }), tool("g2", "Agent", "agent", { status: "in_progress" }),
    tool("g3", "Task: fix it", "task", { status: undefined, approval: { requestId: "q" } }),
    { id: "a1", role: "assistant", text: "Waiting on the helpers." },
  ] },
  { name: "calls awaiting approval and unapproved edits stand alone", settled: false, blocks: [
    prompt, tool("t1", "Read", "read", { preview: { kind: "read", path: "/w/a.ts" } }), { id: "a1", role: "assistant", text: "Next, the edit." },
    tool("t2", "Edit", "edit", { status: undefined, preview: { kind: "write", path: "/w/a.ts" }, approval: { requestId: "q1" } }),
    tool("t3", "Bash", "execute", { status: undefined, approval: { requestId: "q2" } }), { id: "a2", role: "assistant", text: "Approve both, please." },
  ] },
  { name: "the yield message stays the answer while background work runs", settled: false, blocks: [
    prompt, tool("t1", "Read", "read", { preview: { kind: "read", path: "/w/a.ts" } }), { id: "a1", role: "assistant", text: "Started the server; it runs in the background." },
    tool("t2", "Bash", "execute", { background: true, status: "in_progress" }), { id: "a2", role: "assistant", text: "The server finished." },
  ] },
  { name: "hidden and empty blocks drop out", settled: false, blocks: [
    prompt, { id: "r0", role: "reasoning", text: "  " }, tool("todo", "TodoWrite", "Tasks"), tool("w", "tool", "other", { status: "in_progress" }),
    tool("t1", "Read", "read", { status: "in_progress", preview: { kind: "read", path: "/w/a.ts" } }), { id: "a0", role: "assistant", text: "" },
  ] },
  { name: "a compaction turn keeps notices and drops its command and status rows", settled: true, blocks: [
    { id: "c", role: "user", text: "/compact", compaction: { origin: "user" } }, { id: "s1", role: "system", text: "Compacted" },
    { id: "e", role: "system", text: "Summary failed", notice: "error" }, tool("t1", "Read", "read", { preview: { kind: "read", path: "/w/a.ts" } }), { id: "s2", role: "system", text: "Done" },
  ] },
  { name: "phases open on words, keep their thought's id and break edit ties towards edits", settled: true, blocks: [
    prompt, { id: "r1", role: "reasoning", text: "First a look" }, { id: "a1", role: "assistant", text: "## Looking\n\nI'll read the **theme** [file](x.ts)." },
    tool("t1", "Read", "read", { preview: { kind: "read", path: "/w/a.ts" } }), tool("t2", "Edit", "edit", { preview: { kind: "write", path: "/w/a.ts" } }),
    { id: "s", role: "system", text: "Model changed" }, { id: "a2", role: "assistant", text: "```ts\nconst x = 1;\n```" },
    tool("t4", "Bash", "execute"), { id: "a3", role: "assistant", text: "Checking with a helper." }, tool("t3", "Task: check", "task", { status: "failed" }),
    { id: "a4", role: "assistant", text: "Done: *all* `green`, see ![shot](s.png) and __notes__.\n- next line" },
  ] },
  { name: "work before any words is titled by what it did", settled: false, blocks: [
    prompt, tool("t1", "Bash", "execute", { status: "in_progress" }), tool("t2", "Read", "read", { preview: { kind: "read", path: "/w/a.ts" } }),
    tool("t3", "Read", "read", { preview: { kind: "read", path: "/w/b.ts" } }), { id: "ap", role: "approval", text: "Allow Bash", requestId: "q" },
  ] },
];

function turnOutput(input: { blocks: Block[]; settled: boolean }) {
  const blocks = input.blocks.map(turnItemBlock);
  const items = groupTurnItems(blocks, { settled: input.settled });
  const live = !input.settled;
  return {
    items: items.map(itemShape),
    compaction: compactionTurnItems(items).map(itemShape),
    initialThinking: initialThinkingIndex(items),
    lastActivity: lastActivityIndex(items),
    stillRunning: activityStillRunning(blocks),
    status: turnWorkStatus(blocks, { live }),
    activities: items.flatMap((item) => item.type === "activity" ? [{ phases: phasesShape(item.blocks, live) }] : []),
    steps: phasesShape(blocks.filter((block) => block.role !== "user"), live),
  };
}

function phasesShape(blocks: readonly TurnItemBlock[], live: boolean) {
  return buildActivityPhases(blocks).map((phase) => ({
    id: phase.id, kind: phase.kind, headline: phase.headline?.id ?? null, steps: ids(phase.steps), title: activityPhaseTitle(phase, live),
  }));
}

const TOOL_CALLS: { name: string; block: Block; cwd?: string }[] = [
  { name: "a read inside the project", cwd: "/w", block: tool("t", "Read", "read", { preview: { kind: "read", path: "/w/src/a.ts" } }) },
  { name: "a read outside the project", cwd: "/w", block: tool("t", "Read", "read", { preview: { kind: "read", path: "/etc/hosts" } }) },
  { name: "a read with only a file name", cwd: "/w", block: tool("t", "Read", "read", { preview: { kind: "read", fileName: "notes.md" } }) },
  { name: "a phrase is not a path, the write preview's path is", cwd: "/w", block: tool("t", "Edit dependency versions", "edit", { preview: { kind: "write", path: "/w/package.json" } }) },
  { name: "a write preview for another file than the label", cwd: "/w", block: tool("t", "Edit .claude/skills/x/SKILL.md", "edit", { preview: { kind: "write", path: "/Users/me/.claude/skills/x/SKILL.md" } }) },
  { name: "a created file", cwd: "/w", block: tool("t", "Create", "other", { preview: { kind: "write", path: "/w/new.ts" } }) },
  { name: "a search", cwd: "/w", block: tool("t", "Find", "search", { preview: { kind: "search", query: "useTheme" } }) },
  { name: "a skill", cwd: "/w", block: tool("t", "Skill", "skill") },
  { name: "a folder listing", cwd: "/w", block: tool("t", "List", "read", { preview: { kind: "read", path: "/w/src/" } }) },
  { name: "a home path", cwd: "/Users/me/app", block: tool("t", "Read ~/notes/todo.md", "read") },
  { name: "a line suffix", cwd: "/w", block: tool("t", "Read src/a.ts:12", "read") },
  { name: "a remote project", cwd: "remote://m2/w", block: tool("t", "Read", "read", { preview: { kind: "read", path: "remote://m2/w/src/a.ts" } }) },
  { name: "a shell command", cwd: "/w", block: tool("t", "Bash", "execute", { preview: { kind: "shell", command: "pnpm test" } }) },
  { name: "a weak title still running hides", block: tool("t", "tool", "other", { status: "in_progress" }) },
  { name: "a weak title that finished shows", block: tool("t", "tool", "other") },
  { name: "the todo call hides", block: tool("t", "TodoWrite", "Tasks") },
  { name: "a helper waiting on you is no helper yet", block: tool("t", "Task: fix", "task", { status: undefined, approval: { requestId: "q" } }) },
  { name: "a denied call is rejected", block: tool("t", "Bash", "execute", { status: undefined, approval: { requestId: "q", decided: "deny" } }) },
  { name: "a failed call is rejected", block: tool("t", "Bash", "execute", { status: "error" }) },
  { name: "an approval block waiting", block: { id: "ap", role: "approval", text: "Allow Bash", requestId: "q" } },
];

function toolCallOutput(input: { block: Block; cwd?: string }) {
  const block = turnItemBlock(input.block);
  const label = toolCallLabel(block, input.cwd);
  return {
    label,
    state: toolCallState(block),
    hidden: isHiddenTool(block),
    subagent: isSubagentBlock(block),
    category: toolCategory(block),
    display: resolveToolCallDisplay(label, block.tool?.preview, input.cwd),
  };
}

export const TURN_ITEM_VECTORS: Record<string, () => string> = {
  "turn-items/turn": () => vectorFile(TURN_BLOCKS.map((input) => ({ input, output: turnOutput(input) }))),
  "turn-items/tool-call": () => vectorFile(TOOL_CALLS.map((input) => ({ input, output: toolCallOutput(input) }))),
};
