import { expect, test } from "vitest";
import type { Block, HostSession, NativeAgent } from "@minicode/protocol";
import { builtinRunsOf, builtinRunsReader } from "./index";

const session = (blocks: Block[], busy: boolean, backgroundTasks?: string[]): HostSession => ({
  projectId: "p", revision: 1, status: busy ? "running" : "idle", createdAt: 0, updatedAt: 0,
  session: { id: "s", cwd: "/w", harness: "claude", model: "claude:opus-5-5", modelSettings: {}, runtimeMode: "supervised", title: "T", busy, blocks, ...(backgroundTasks ? { backgroundTasks } : {}) },
} as HostSession);
const ask = (id: string, startedAt: number): Block => ({ id, role: "user", text: id, turn: { runId: id, state: "running" }, startedAt });
const run = (id: string, status: string, extra: object = {}): Block => ({
  id, role: "tool", title: `Task: ${id}`, kind: "task", status,
  agentRun: { name: `Task: ${id} run`, model: "claude-haiku-4-5", steps: [{ id: `${id}-read`, kind: "tool", text: "Read src/auth.ts", toolKind: "read", status: "in_progress" }] }, ...extra,
});
// An earlier turn left `stale` open; the latest turn runs `live` and finished `done`.
const blocks = [ask("u1", 1000), run("stale", "in_progress"), ask("u2", 2000), run("live", "in_progress"), run("done", "completed", { detail: "Three paths refresh the ticket." })];

// Owner 2026-10-15 (core `builtinSubagents`). Defects: a call an earlier turn left open, or the
// latest turn's once the session stops, reads as running; a live run misses its words or model.
test("a run is working only while the shared rule says it runs, and an open call it doesn't is stopped", () => {
  const working = builtinRunsOf(session(blocks, true));
  expect(working.map(item => [item.id, item.state, item.status.label, item.status.live])).toEqual([
    ["stale", "stopped", "Stopped", false], ["live", "working", "Reading file…", true], ["done", "done", "Done", false],
  ]);
  expect(working[1]).toMatchObject({ name: "live run", brief: "live run", model: "claude-haiku-4-5", startedAt: 2000 });
  expect(working[2]!.report).toBe("Three paths refresh the ticket.");
  expect(builtinRunsOf(session(blocks, false)).map(item => item.state)).toEqual(["stopped", "stopped", "done"]);
  // Background work keeps the session working, as the desktop counts it, and runs an earlier turn's call it lists.
  expect(builtinRunsOf(session(blocks, false, ["Task: stale"])).map(item => item.state)).toEqual(["working", "working", "done"]);
});

// Defect: a streaming delta that changes no run hands back new run objects, re-rendering every row.
test("a delta that changes no run keeps the runs it read before", () => {
  const read = builtinRunsReader();
  const first = read(session(blocks, true));
  expect(read(session([...blocks, { id: "a", role: "assistant", text: "Reading." }], true))).toBe(first);
  expect(read(undefined)).toEqual([]);
});

test("canonical native execution keeps running after its parent settles and uses callId, not the tool row id or name", () => {
  const value = session([ask("u1", 1000), run("tool-row", "in_progress", { callId: "native-call" })], false);
  value.session.nativeAgents = [{ id: "na-worker", name: "Native worker", profile: "stop_only", availability: "addressable", sourceCallIds: ["native-call"], execution: { id: "ne-worker", state: "running", startedAt: 2500 } }];
  expect(builtinRunsOf(value)[0]).toMatchObject({ id: "na-worker", blockId: "tool-row", name: "Native worker", state: "working", startedAt: 2500, native: { id: "na-worker" } });
  const unrelated = { ...value, session: { ...value.session, nativeAgents: [{ ...value.session.nativeAgents[0]!, sourceCallIds: ["unrelated"] }] } };
  expect(builtinRunsOf(unrelated)[0]).toMatchObject({ state: "stopped" });
  expect(builtinRunsOf(unrelated)[0]!.native).toBeUndefined();
  const unlinked = { ...value, session: { ...value.session, blocks: [run("native-call", "in_progress")] } };
  expect(builtinRunsOf(unlinked)[0]!.native).toBeUndefined();
});

test("a native profile or availability update cannot be lost when the transcript and status words did not change", () => {
  const value = session([run("tool-row", "in_progress", { callId: "native-call" })], false);
  const agent: NativeAgent = { id: "na-worker", name: "Native worker", sourceCallIds: ["native-call"], profile: "read_only", availability: "addressable", execution: { id: "ne-worker", state: "running" } };
  value.session.nativeAgents = [agent];
  const read = builtinRunsReader();
  const first = read(value);
  const next = read({ ...value, session: { ...value.session, nativeAgents: [{ ...agent, profile: "running_steer" }] } });
  expect(next).not.toBe(first);
  expect(next[0]!.native?.profile).toBe("running_steer");
  expect(next[0]!.status.label).toBe(first[0]!.status.label);
});

test("two native children of one call retain separate rows", () => {
  const value = session([ask("u1", 1000), run("spawn", "in_progress", { callId: "call-spawn" })], false);
  value.session.nativeAgents = ["one", "two"].map(id => ({ id, name: `Child ${id}`, profile: "stop_only" as const, availability: "addressable" as const, sourceCallIds: ["call-spawn"], execution: { id: `exec-${id}`, state: "running" as const } }));
  expect(builtinRunsOf(value).map(item => [item.id, item.native?.id])).toEqual([["one", "one"], ["two", "two"]]);
});

// iOS's rule, kept for every app (research 2026-10-27, section 5 item 2): a native agent whose tool row is gone still shows.
test("an edited-away source call cannot erase the canonical native agent or change its navigation identity", () => {
  const value = session([run("spawn", "in_progress", { callId: "call-spawn" })], false);
  value.session.nativeAgents = [{ id: "one", name: "Surviving child", profile: "stop_only", availability: "addressable", sourceCallIds: ["call-spawn"], execution: { id: "exec-one", state: "running" } }];
  const before = builtinRunsOf(value)[0]!;
  const after = builtinRunsOf({ ...value, session: { ...value.session, blocks: [] } });
  expect(after).toHaveLength(1);
  expect(after[0]).toMatchObject({ id: before.id, name: "Surviving child", native: { id: "one" }, state: "working", brief: "" });
});

test("a native agent restarted by later calls stays one row, at its newest call, named as spawned", () => {
  const restart = (id: string, title: string, status: string) => ({ ...run(id, status, { callId: `call-${id}` }), title, agentRun: { name: title, steps: [] } });
  const value = session([
    ask("u1", 1000), restart("first", "Lane B mobile rail projects", "completed"),
    ask("u2", 2000), restart("second", "Editing ~/.minicode/worktrees/lane-b/rail.rs", "completed"),
    ask("u3", 3000), restart("third", "Lane B mobile rail projects", "in_progress"),
  ], false);
  value.session.nativeAgents = [{ id: "lane-b", name: "Lane B mobile rail projects", profile: "stop_only", availability: "addressable", sourceCallIds: ["call-first", "call-second", "call-third"], execution: { id: "exec-third", state: "running" } }];
  expect(builtinRunsOf(value).map(item => [item.id, item.blockId, item.name, item.state])).toEqual([["lane-b", "third", "Lane B mobile rail projects", "working"]]);
});

test("a run's brief is the prompt its parent sent, else its label", () => {
  const asked = "Unify the phone's model controls into one button.\n\nKeep effort per model.";
  const spawn = (id: string, prompt?: string): Block => ({
    ...run(id, "in_progress", { callId: `call-${id}` }), title: "Mobile unified model picker",
    agentRun: { name: "Mobile unified model picker", ...(prompt ? { prompt } : {}), steps: [] },
  });
  const value = session([ask("u1", 1000), spawn("asked", asked), spawn("bare")], true);
  expect(builtinRunsOf(value).map(item => [item.name, item.brief])).toEqual([
    ["Mobile unified model picker", asked], ["Mobile unified model picker", "Mobile unified model picker"],
  ]);
  value.session.nativeAgents = [{ id: "na", name: "Mobile unified model picker", profile: "read_only", availability: "addressable", sourceCallIds: ["call-asked"], execution: { id: "ne", state: "running" } }];
  expect(builtinRunsOf({ ...value })[0]).toMatchObject({ id: "na", brief: asked });
});
