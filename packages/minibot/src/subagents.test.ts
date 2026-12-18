import type { AgentStep, Block, HostSession, HostSessionSummary, NativeAgent, NativeExecutionState, WatchedRow, WatchedSession, WatchedSessions } from "@minicode/protocol";
import { FACE_COLORS, SHAPES } from "./shapes";
import { agentMascot, archivedSideChats, sessionMascot, subagentPanel, subagentRunView, subagentSummary, type SubagentRow } from "./subagents";

// Plan 2026-10-26-minibot-polish, task 9.1, and mock round 6 (`22-sub-agents.html`, README "Each
// row's states" and Assumptions 3-4). Expected words are core's agentRowStatus/nativeAgentStatus
// labels as research.md section 2 tables them.

const ask = (id: string, startedAt: number): Block => ({ id, role: "user", text: id, turn: { runId: id, state: "settled" }, startedAt });
const step = (id: string, kind: AgentStep["kind"], text: string, status?: string): AgentStep => ({ id, kind, text, ...(kind === "tool" ? { toolKind: "read", status: status ?? "completed" } : {}) });
const spawn = (id: string, steps: AgentStep[], status = "completed", extra: object = {}): Block => ({
  id, role: "tool", title: `Task: ${id} brief`, kind: "task", status, callId: `call-${id}`,
  agentRun: { name: `Task: ${id} brief`, model: "claude-haiku-4-5", steps }, ...extra,
});
const native = (id: string, state: NativeExecutionState | undefined, extra: Partial<NativeAgent> = {}): NativeAgent => ({
  id, name: `Run ${id}`, profile: "stop_only", availability: "addressable", sourceCallIds: [`call-${id}`], model: "claude-opus-5-5", effort: "high",
  ...(state ? { execution: { id: `exec-${id}`, state, startedAt: 0 } } : {}), ...extra,
});
const home = (blocks: Block[], agents: NativeAgent[] = [], running = false): HostSession => ({
  projectId: "p", revision: 1, status: running ? "running" : "idle", createdAt: 0, updatedAt: 0,
  session: { id: "home", cwd: "/w", harness: "claude", model: "claude:opus-5-5", modelSettings: {}, runtimeMode: "supervised", title: "Mini", busy: running, blocks, nativeAgents: agents },
} as HostSession);
const child = (id: string, createdAt: number, extra: Partial<WatchedRow> = {}, relation: WatchedSession["relation"] = "child"): WatchedSession => ({
  sessionId: id, relation, reports: true,
  row: { title: `Child ${id}`, projectId: "p", status: "idle", needsInput: false, createdAt, harness: "codex", modelSettings: { effort: "high" }, latestTurn: { runId: `r-${id}`, state: "settled", startedAt: createdAt, endedAt: createdAt + 10 }, ...extra } as WatchedRow,
});
const watching = (...sessions: WatchedSession[]): WatchedSessions => ({ sessions });
const all = (panel: ReturnType<typeof subagentPanel>) => [...panel.agents, ...panel.builtin, ...panel.earlier];
const words = (row: SubagentRow) => ({ label: row.view.work.label, tone: row.view.tone, needsYou: row.needsYou });

// Defects: a failed or waiting run reads as finished, a native approval stays invisible because
// `needsInput` ignores it, or a run outliving Mini's turn reads as plainly running.
describe("built-in rows take core's words for every native state", () => {
  const running = [step("s1", "tool", "Read src/auth.ts", "in_progress")];
  const cases: [string, NativeAgent, ReturnType<typeof words>][] = [
    ["running", native("a", "running"), { label: "Reading file…", tone: "run", needsYou: false }],
    ["approval", native("a", "running", { interactions: [{ kind: "approval", requestId: "q", title: "Fetch?", executionId: "exec-a" }] }), { label: "Waiting for approval…", tone: "need", needsYou: true }],
    ["question", native("a", "waiting", { interactions: [{ kind: "question", requestId: "q", title: "Which?", executionId: "exec-a" }] }), { label: "Asking a question…", tone: "need", needsYou: true }],
    ["waiting", native("a", "waiting"), { label: "Waiting…", tone: "need", needsYou: true }],
    ["settled", native("a", "settled"), { label: "Done", tone: "done", needsYou: false }],
    ["failed", native("a", "failed"), { label: "Failed", tone: "failed", needsYou: false }],
    ["stopped by the user", native("a", "stopped", { execution: { id: "exec-a", state: "stopped", stoppedBy: { kind: "user" } } }), { label: "Stopped by you", tone: "stopped", needsYou: false }],
    ["interrupted", native("a", "interrupted"), { label: "Stopped", tone: "stopped", needsYou: false }],
    ["unknown", native("a", "unknown"), { label: "State unknown", tone: "quiet", needsYou: false }],
    ["gone", native("a", "running", { availability: "process_gone" }), { label: "Process ended", tone: "quiet", needsYou: false }],
  ];
  it.each(cases)("%s", (_, agent, expected) => {
    const panel = subagentPanel(home([ask("u1", 1000), spawn("a", running, "in_progress")], [agent], true), undefined);
    expect(panel.builtin.map(words)).toEqual([expected]);
  });

  it("a run still working after Mini's turn ended keeps its own live step", () => {
    const row = subagentPanel(home([ask("u1", 1000), spawn("a", running, "in_progress")], [native("a", "running")], false), undefined).builtin[0]!;
    expect(words(row)).toEqual({ label: "Reading file…", tone: "run", needsYou: false });
    expect(row.busy).toBe(true);
  });

  it("a tool-only run reads its tool call: a rejected one failed, an open one in the latest working turn runs", () => {
    const panel = subagentPanel(home([ask("u1", 1000), spawn("bad", [], "failed"), spawn("live", running, "in_progress")], [], true), undefined);
    expect(panel.builtin.map(row => [row.title, row.view.work.label, row.view.tone])).toEqual([["bad brief", "Failed", "failed"], ["live brief", "Reading file…", "run"]]);
  });
});

// Defects: a failed child reads "Finished" or a child's question reads as an approval.
describe("agent rows take agentRowStatus's words", () => {
  const cases: [string, Partial<WatchedRow>, ReturnType<typeof words>][] = [
    ["approval", { needsInput: true, attention: { kind: "approval" } as WatchedRow["attention"] }, { label: "Waiting for approval…", tone: "need", needsYou: true }],
    ["question", { needsInput: true, attention: { kind: "question" } as WatchedRow["attention"] }, { label: "Asking a question…", tone: "need", needsYou: true }],
    ["failed", { latestTurn: { runId: "r", state: "failed" } }, { label: "Failed", tone: "failed", needsYou: false }],
    ["done", {}, { label: "Done", tone: "done", needsYou: false }],
    ["stopped by the user", { latestTurn: { runId: "r", state: "stopped", stoppedBy: { kind: "user" } } }, { label: "Stopped by you", tone: "stopped", needsYou: false }],
    ["background", { backgroundTasks: 2 }, { label: "2 background commands…", tone: "background", needsYou: false }],
  ];
  it.each(cases)("%s", (_, row, expected) => {
    expect(subagentPanel(home([]), watching(child("c", 5, row))).agents.map(words)).toEqual([expected]);
  });

  it("a running child is live, with Minicode's first thinking words until its own session says more", () => {
    const row = subagentPanel(home([]), watching(child("c", 5, { status: "running", latestTurn: { runId: "r", state: "running" } }))).agents[0]!;
    expect(row).toMatchObject({ busy: true, view: { tone: "run", work: { live: true } } });
    expect(row.view.work.label).toMatch(/…$/);
  });

  it("archived and deleted children leave the panel, counts and turn pills, not receipt identity", () => {
    const archived = { id: "archived", title: "Archived child", projectId: "p", revision: 1, status: "idle", harness: "codex", model: "codex:gpt", runtimeMode: "supervised", cwd: "/w", createdAt: 2, updatedAt: 3, parentSessionId: "home", archived: true } as HostSessionSummary;
    const gone: WatchedSession = { sessionId: "gone", relation: "child", reports: true, tombstone: { title: "Old child", affected: 0, deletedAt: 9, deletedBy: { kind: "user" }, createdAt: 3 } };
    const panel = subagentPanel(home([ask("u1", 1), ask("u2", 4)]), watching(child("c", 5), child("op", 6, {}, "started"), child("w", 7, {}, "watched"), gone), undefined, [archived]);
    expect(all(panel).map(row => row.title)).toEqual(["Child c"]);
    expect(panel.count).toBe(1);
    expect(subagentSummary(all(panel))).toMatchObject({ count: 1, done: 1 });
    expect(panel.children.map(row => row.sessionId)).toEqual(["c", "gone", "archived"]);
  });
});

// Defects: rows keep transcript order instead of Minicode's priority, a failure sinks under
// working rows, or older rows lead their group.
it("orders each group by Minicode's priority, needs (failures included), working, done, then idle, newest first", () => {
  const steps = [step("s", "tool", "Read a", "in_progress")];
  const blocks = [ask("u1", 1000), spawn("done", []), spawn("work", steps, "in_progress"), spawn("fail", [], "failed"), spawn("ask", steps, "in_progress"), spawn("done2", [])];
  const agents = [native("done", "settled"), native("work", "running"), native("fail", "failed"), native("ask", "waiting"), native("done2", "settled", { execution: { id: "e", state: "settled", startedAt: 2000 } })];
  const panel = subagentPanel(home(blocks, agents, true), watching(
    child("idle", 1001, { latestTurn: null }), child("run", 1002, { status: "running", latestTurn: { runId: "r", state: "running" } }), child("old", 1003), child("new", 1004), child("bad", 1005, { latestTurn: { runId: "r", state: "failed" } }),
  ));
  expect(panel.builtin.map(row => row.title)).toEqual(["Run ask", "Run fail", "Run work", "Run done2", "Run done"]);
  expect(panel.agents.map(row => row.title)).toEqual(["Child bad", "Child run", "Child new", "Child old", "Child idle"]);
});

// Mock README Assumption 3. Defects: an older turn's settled runs crowd the list, an active run
// from an older turn folds away, or the latest turn's settled runs fold.
describe("Earlier", () => {
  const blocks = [ask("u1", 1000), spawn("oldDone", []), spawn("oldWork", [], "in_progress"), spawn("oldFail", [], "failed"), ask("u2", 2000), spawn("newDone", [])];
  const agents = [native("oldDone", "settled"), native("oldWork", "running"), native("newDone", "settled")];

  it("folds settled runs from turns before the latest turn that started sub-agents, newest first, and never an active one", () => {
    const panel = subagentPanel(home(blocks, agents, true), watching(child("oldChild", 1500), child("oldAsk", 1600, { needsInput: true }), child("newChild", 2500)));
    expect(panel.builtin.map(row => row.title)).toEqual(["Run oldWork", "Run newDone"]);
    expect(panel.agents.map(row => row.title)).toEqual(["Child oldAsk", "Child newChild"]);
    expect(panel.earlier.map(row => row.title)).toEqual(["Child oldChild", "oldFail brief", "Run oldDone"]);
    expect(panel.count).toBe(7);
  });

  it("keeps everything when the latest turn that started sub-agents is the only one", () => {
    const panel = subagentPanel(home([ask("u1", 1000), spawn("a", []), ask("u2", 2000)], [native("a", "settled")]), watching(child("c", 1500)));
    expect(panel.earlier).toEqual([]);
    expect(all(panel)).toHaveLength(2);
  });

  it("a child started in the latest turn keeps that turn's settled runs listed", () => {
    const panel = subagentPanel(home(blocks.slice(0, 5), agents.slice(0, 2), true), watching(child("late", 2100)));
    expect(panel.earlier.map(row => row.title)).toEqual(["oldFail brief", "Run oldDone"]);
  });
});

// Mock signal A. Defects: the pill misses a run that needs the user, or counts a failure as done.
describe("subagentSummary", () => {
  const rowsOf = (blocks: Block[], agents: NativeAgent[], running: boolean) => all(subagentPanel(home(blocks, agents, running), undefined));
  const steps = [step("s", "tool", "Read a", "in_progress")];

  it("counts what needs the user first, then work, and leads its faces in panel order", () => {
    const rows = rowsOf([ask("u1", 1000), spawn("a", steps, "in_progress"), spawn("b", steps, "in_progress"), spawn("c", []), spawn("d", [], "failed")],
      [native("a", "running"), native("b", "waiting", { interactions: [{ kind: "approval", requestId: "q", title: "?", executionId: "exec-b" }] }), native("c", "settled")], true);
    const summary = subagentSummary(rows);
    expect(summary).toMatchObject({ count: 4, needsYou: 1, working: 1, background: 0, failed: 1, done: 1, attention: true });
    expect(summary.faces.map(row => row.title)).toEqual(["Run b", "d brief", "Run a"]);
    expect(summary.lead).toBe(summary.faces[0]);
    expect(summary.lead?.view.work.label).toBe("Waiting for approval…");
  });

  it("keeps counts and the canonical lead outcome for settled, failed and running groups", () => {
    expect(subagentSummary(rowsOf([ask("u1", 1000), spawn("c", []), spawn("e", [])], [], false))).toMatchObject({ count: 2, done: 2, lead: { view: { tone: "done" } } });
    expect(subagentSummary(rowsOf([ask("u1", 1000), spawn("c", []), spawn("e", [], "failed")], [], false))).toMatchObject({ failed: 1, done: 1, lead: { view: { tone: "failed" } } });
    expect(subagentSummary(rowsOf([ask("u1", 1000), spawn("a", steps, "in_progress"), spawn("b", steps, "in_progress")], [native("a", "running"), native("b", "running")], false))).toMatchObject({ working: 2, lead: { view: { work: { label: "Reading file…" } } } });
  });
});

// Mock "One run, opened" and the round-6 Amendment (an opened run ends on its last step). Defects:
// the result repeats as a step or shows while the run still works, a failure reads as done, or
// Stop shows where the profile can't stop.
describe("subagentRunView", () => {
  const steps = [step("s1", "tool", "Read MAP.md"), step("s2", "tool", "Run ls"), step("s3", "message", "Two repos lack a line.")];
  const view = (state: NativeExecutionState, extra: Partial<NativeAgent> = {}, running = false) => {
    const value = home([ask("u1", 1000), spawn("a", state === "running" ? steps.slice(0, 2) : steps, state === "running" ? "in_progress" : "completed")], [native("a", state, extra)], running);
    const row = subagentPanel(value, undefined).builtin[0]!;
    return subagentRunView(value, row);
  };

  it("a settled run ends on its last message as the result, after its steps", () => {
    expect(view("settled")).toMatchObject({ brief: "a brief", result: "Two repos lack a line.", ending: "Done · 2 steps", runtime: { harness: "claude", model: "claude-opus-5-5", effort: "high" } });
    expect(view("settled").steps.map(item => item.id)).toEqual(["s1", "s2"]);
    expect(view("failed").ending).toBe("Failed after 2 steps");
    expect(view("stopped", { execution: { id: "exec-a", state: "stopped", stoppedBy: { kind: "user" } } }).ending).toBe("Stopped by you");
  });

  // Defect: a refused stop on a run that then finished turns it into a failure.
  it("an ended run takes its tone and ending from how it ended, not from a refused operation", () => {
    const refused = { lastOperation: { operationId: "op", action: "stop" as const, actor: { kind: "user" as const }, at: 1, executionId: "exec-a", admission: "refused" as const, reason: "already ending", reportedBy: "harness" as const } };
    const value = home([ask("u1", 1000), spawn("a", steps)], [native("a", "settled", refused)]);
    const row = subagentPanel(value, undefined).builtin[0]!;
    expect({ tone: row.view.tone, key: row.view.work.key, priority: row.priority }).toEqual({ tone: "done", key: "done", priority: subagentPanel(home([ask("u1", 1000), spawn("a", steps)], [native("a", "settled")]), undefined).builtin[0]!.priority });
    expect(row.view.work.label).toBe("Stop refused · already ending · Done");
    expect(subagentRunView(value, row).ending).toBe("Done · 2 steps");
    expect(view("stopped", refused).ending).toBe("Stop refused · already ending · Stopped");
  });

  it("a working run has no result or ending, and its actions follow its profile", () => {
    const running = view("running", {}, true);
    expect(running.result).toBeUndefined();
    expect(running.ending).toBeUndefined();
    expect(running.steps.map(item => item.id)).toEqual(["s1", "s2"]);
    expect(running.actions).toEqual({ live: true, stop: true, message: false });
    expect(running.controls?.stop).toEqual({ executionId: "exec-a" });
    expect(view("running", { profile: "read_only" }, true).actions.stop).toBe(false);
  });

  it("carries the run's approvals and questions to answer", () => {
    const interaction = { kind: "approval" as const, requestId: "q", title: "Fetch?", executionId: "exec-a" };
    expect(view("running", { interactions: [interaction] }, true).interactions).toEqual([interaction]);
  });

  it("a tool-only run offers no controls", () => {
    const value = home([ask("u1", 1000), spawn("a", steps)]);
    const opened = subagentRunView(value, subagentPanel(value, undefined).builtin[0]!);
    expect(opened).toMatchObject({ result: "Two repos lack a line.", ending: "Done · 2 steps", interactions: [], actions: { live: false, stop: false, message: false } });
    expect(opened.controls).toBeUndefined();
  });
});

it("a row carries the harness and effort its run reports; a built-in run is Mini's helper face, an agent its session's", () => {
  const followed = home([]);
  followed.session = { ...followed.session, id: "c", model: "codex:gpt-6" };
  const panel = subagentPanel(home([ask("u1", 1000), spawn("a", [])], [native("a", "settled")]), watching(child("c", 1500)), new Map([["c", followed]]));
  expect(panel.builtin[0]).toMatchObject({ kind: "builtin", harness: "claude", model: "claude-opus-5-5", effort: "high", face: { kind: "helper" } });
  expect(panel.agents[0]).toMatchObject({ kind: "agent", sessionId: "c", harness: "codex", effort: "high", face: { kind: "session", sessionId: "c" } });
  expect(panel.agents[0]!.model).toBe("codex:gpt-6");
});

// Owner: a person restores side chats; sub-agents come back through the home session's CLI.
// Defects: an archived sub-agent or a live chat reaches the restore list, or the newest isn't first.
test("the restore list holds archived side chats, newest first", () => {
  const row = (id: string, updatedAt: number, fields: object = {}) => ({ id, updatedAt, archived: true, ...fields });
  const rows = [row("old", 1), row("agent", 3, { parentSessionId: "old" }), row("live", 4, { archived: false }), row("new", 2)];
  expect(archivedSideChats(rows).map(chat => chat.id)).toEqual(["new", "old"]);
});

// Defects: a sub-agent wears the face of the session that started it, its mascot changes between
// screens or clients, or the set of mascots collapses so most agents look alike.
describe("agentMascot", () => {
  const ids = Array.from({ length: 400 }, (_, index) => `019a${String(index).padStart(4, "0")}-7d1a-7c3e-9f00-1a2b3c4d5e6f`);
  const key = (mascot: { shape: string; color: string }) => `${mascot.shape}|${mascot.color.toLowerCase()}`;

  it("draws the same mascot for the same session, and spreads over shapes and colors", () => {
    expect(agentMascot(ids[0]!)).toEqual(agentMascot(ids[0]!));
    const seen = ids.map(id => agentMascot(id));
    expect(new Set(seen.map(item => item.shape)).size).toBe(SHAPES.length);
    expect(new Set(seen.map(item => item.color)).size).toBe(FACE_COLORS.length);
  });

  it("never wears the main session's profile face, in any letter case", () => {
    for (const shape of SHAPES) for (const color of FACE_COLORS) {
      const parent = { shape: shape.id, color: color.value.toUpperCase() };
      for (const id of ids) expect(key(agentMascot(id, parent))).not.toBe(key(parent));
    }
  });

  it("never wears the mascot of the agent above it, down a chain of agents", () => {
    const main = { sessionId: "main", shape: SHAPES[0]!.id, color: FACE_COLORS[0]!.value };
    for (const parent of ids) for (const child of ids) {
      if (parent === child) continue;
      const parentOf = (id: string) => id === child ? parent : id === parent ? "main" : undefined;
      const worn = sessionMascot(parent, parentOf, main)!, mascot = sessionMascot(child, parentOf, main)!;
      expect(key(mascot)).not.toBe(key(worn));
    }
  });

  it("leaves a side chat its pebble", () => {
    expect(sessionMascot("side", () => undefined, { sessionId: "main" })).toBeUndefined();
  });
});
