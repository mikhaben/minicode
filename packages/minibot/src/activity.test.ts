import type { AgentTurnView, ReplyPart } from "@minicode/core";
import type { Block } from "@minicode/protocol";
import { turnActivity } from "./activity";

const read = (id: string): Block => ({ id, role: "tool", kind: "read", title: "Read file", status: "completed", preview: { kind: "read", path: `/project/src/${id}.ts` } });
const run = (id: string, status = "completed"): Block => ({ id, role: "tool", kind: "execute", title: "Run tests", status });
const text = (id: string, value: string, streaming = false): Block => ({ id, role: "assistant", text: value, ...(streaming ? { streaming } : {}) });
function turn(blocks: Block[], extra: Partial<AgentTurnView> = {}): AgentTurnView {
  const parts: ReplyPart[] = blocks.flatMap(block => block.role === "assistant" ? [{ kind: "markdown" as const, id: block.id, text: (block as { text: string }).text, streaming: !!(block as { streaming?: boolean }).streaming }] : []);
  return { kind: "agent", id: "agent:t", state: "done", harness: "claude", model: "opus", parts, streaming: false, copyText: "", blocks, ...extra };
}
const shape = (value: ReturnType<typeof turnActivity>) => ({
  entries: value.entries.map(entry => entry.kind === "part" ? `part:${entry.part.id}` : `batch:${entry.batch.summary}`),
  live: value.live && { label: value.status.work.label, steps: value.live.steps.map(step => step.title) },
});

// Plan 2026-10-26-minibot-polish, task 6.1 (owner pick 5C): a turn's work and reply in the order the
// agent produced them, settled batches folded under Minicode's summary, and one live batch at the end.
// Defects: every batch piles up after the reply, a streaming or waiting turn still shows the live
// bubble, the live bubble keeps a batch that already settled, or a failure hides behind a count.
test("settled batches sit between the reply parts they came before", () => {
  const value = turnActivity(turn([read("a"), read("b"), run("one"), { id: "edit", role: "tool", kind: "edit", title: "Edit file", status: "completed", preview: { kind: "write", path: "/project/src/main.ts" } }, text("reply", "Fixed."), run("two"), text("after", "Checked.")]));
  expect(shape(value)).toEqual({ entries: ["batch:Read 2 files · Ran a command · Edited main.ts", "part:reply", "batch:Ran a command", "part:after"], live: undefined });
});

test("a running turn shows its trailing work live, in workStatus's words, with its steps", () => {
  expect(shape(turnActivity(turn([text("intro", "Let me look."), read("a"), run("now", "in_progress")], { state: "running" })))).toEqual({
    entries: ["part:intro"], live: { label: "Running command…", steps: ["Read a.ts", "Run tests"] },
  });
  expect(shape(turnActivity(turn([], { state: "running" })))).toEqual({ entries: [], live: { label: "Thinking…", steps: [] } });
});

test("a streaming reply or an open request takes the live bubble's place", () => {
  expect(shape(turnActivity(turn([read("a"), text("reply", "Here", true)], { state: "running", streaming: true })))).toEqual({ entries: ["batch:Read a.ts", "part:reply"], live: undefined });
  expect(shape(turnActivity(turn([read("a")], { state: "running", requestOpen: true })))).toEqual({ entries: ["batch:Read a.ts"], live: undefined });
});

// Defect: a report or steer that splits a running turn leaves its earlier segment live too, so the chat shows two bubbles.
test("only the last segment of a running turn split by a steer is live", () => {
  expect(shape(turnActivity(turn([text("intro", "Checking."), read("a"), run("one")], { state: "running", continues: true })))).toEqual({
    entries: ["part:intro", "batch:Read a.ts · Ran a command"], live: undefined,
  });
  expect(shape(turnActivity(turn([run("two", "in_progress")], { state: "running", continuation: true })))).toEqual({
    entries: [], live: { label: "Running command…", steps: ["Run tests"] },
  });
});

test("a turn that ended over background work has no trailing live bubble", () => {
  expect(shape(turnActivity(turn([run("one"), text("reply", "Built.")], { background: { tasks: ["notarytool wait"] } })))).toEqual({
    entries: ["batch:Ran a command", "part:reply"], live: undefined,
  });
});

test("a failed batch says so on its folded line", () => {
  const value = turnActivity(turn([run("bad", "failed")]));
  expect(value.entries).toMatchObject([{ kind: "batch", batch: { summary: "A command failed", failed: true } }]);
});
