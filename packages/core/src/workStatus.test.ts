import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { backgroundTaskGroups } from "./index";
import type { Block } from "@minicode/protocol";
import { backgroundWaitStatus, builtinSubagents, HeldIds, StatusTicker, WORK_HOLD_MS, WORK_TICK_MS, wakeLine, workItemsOfBlocks, workStatus, workSummaryLine, type BackgroundWork, type SubagentStep, type WorkStatus } from "./workStatus";

it("partitions ordered duplicate titles without fabricating numeric-summary titles", () => {
  expect(backgroundTaskGroups({ tasks: ["same", "same", "cmd", "cmd"], agents: 2 })).toEqual({ total: 4, agents: { count: 2, titles: ["same", "same"] }, commands: { count: 2, titles: ["cmd", "cmd"] } });
  expect(backgroundTaskGroups({ tasks: 3, agents: 9 })).toEqual({ total: 3, agents: { count: 3 }, commands: { count: 0 } });
  expect(backgroundTaskGroups({ tasks: ["cmd"], agents: -1 }).commands).toEqual({ count: 1, titles: ["cmd"] });
});

type Tool = Extract<Block, { role: "tool" }>;
const tool = (id: string, title: string, extra: Partial<Tool> = {}): Block => ({ role: "tool", id, title, status: "completed", ...extra });
const read = (id: string, path: string) => tool(id, `Read ${path}`, { kind: "read", preview: { kind: "read", path } });
const edit = (id: string, path: string) => tool(id, `Edit ${path}`, { kind: "edit", preview: { kind: "write", path } });
const shell = (id: string, command: string, extra: Partial<Tool> = {}) => tool(id, command, { kind: "execute", preview: { kind: "shell" }, ...extra });
const search = (id: string, query: string) => tool(id, `grep ${query}`, { kind: "search", preview: { kind: "search", query } });
const agent = (id: string, title: string, status = "in_progress") => tool(id, title, { kind: "task", status });
const thought = (id: string): Block => ({ role: "reasoning", id, text: "Checking the refresh path." });
const prose = (id: string): Block => ({ role: "assistant", id, text: "Looking at the store." });
const live = (blocks: Block[], options: { question?: boolean; background?: BackgroundWork } = {}) => workStatus(workItemsOfBlocks(blocks), { live: true, ...options });

const FIXED = new Set([
  "Thinking…", "Pondering…", "Considering…", "Working it through…", "Waiting for approval…", "Asking a question…",
  "Running command…", "Editing file…", "Reading file…", "Exploring project…", "Running agent…", "Using tool…",
]);

describe("workStatus while live", () => {
  it("shows a wait only while its latest tool is explicitly waiting", () => {
    const waiting = tool("w", "Wait", { kind: "wait", status: "in_progress" });
    expect(live([prose("p"), waiting])).toEqual({ key: "w", label: "Waiting…", live: true, wave: true });
    expect(live([waiting, shell("s", "pnpm test")]).label).toBe("Running command…");
    expect(live([waiting, prose("p")]).label).toBe("Thinking…");
    expect(live([tool("o", "Wait", { kind: "other", status: "in_progress" })]).label).toBe("Using tool…");
    expect(workStatus(workItemsOfBlocks([waiting]), { live: false })).toMatchObject({ label: "Ran a tool", wave: false });
  });

  it.each(["completed", "failed", "cancelled", undefined])("uses the current background status or neutral work after a wait with status %s", (status) => {
    const ended = tool("w", "Wait", { kind: "wait", status });
    expect(live([prose("p"), ended]).label).toBe("Working…");
    expect(live([ended], { background: { tasks: ["Review"], agents: 1 } }).label).toBe("Background agent · Review…");
  });

  // Defect: a live status naming the tool, its command or the file it touches.
  it("names the latest activity in fixed words, never its tool name, command or path", () => {
    const calls: [Block, string][] = [
      [read("r", "src/secret/refresh.ts"), "Reading file…"],
      [search("s", "useRefreshToken"), "Exploring project…"],
      [edit("e", "src/secret/refresh.ts"), "Editing file…"],
      [shell("x", "pnpm vitest run src/secret"), "Running command…"],
      [agent("a", "Agent Explore the refresh flow"), "Running agent…"],
      [tool("m", "mcp__github__create_issue", { kind: "other" }), "Using tool…"],
    ];
    for (const [call, label] of calls) {
      const status = live([prose("p"), call]);
      expect(status).toEqual({ key: call.id, label, live: true, wave: true });
      expect(FIXED.has(status.label)).toBe(true);
      for (const word of ["secret", "refresh", "vitest", "github", "Explore", "useRefreshToken"]) expect(status.label).not.toContain(word);
    }
  });

  it("rotates the thinking words with each new thought or prose block", () => {
    expect(live([]).label).toBe("Thinking…");
    expect(live([thought("t1")]).label).toBe("Thinking…");
    expect(live([thought("t1"), prose("p1")]).label).toBe("Pondering…");
    expect(live([thought("t1"), prose("p1"), read("r", "a.ts"), thought("t2")]).label).toBe("Considering…");
    expect(live([thought("t1"), prose("p1"), thought("t2"), prose("p2")]).label).toBe("Working it through…");
    expect(live([thought("t1"), prose("p1"), thought("t2"), prose("p2"), thought("t3")]).label).toBe("Thinking…");
  });

  // Defect: the wave moving while the user has to act, or a waiting call losing to later activity.
  it("waits for approval or a question without the wave", () => {
    const pending = tool("e", "Edit src/app.ts", { kind: "edit", status: "pending", approval: { requestId: "q", decided: null } });
    const waiting = tool("w", "Wait for subagent", { kind: "wait", status: "in_progress" });
    expect(live([pending, thought("t")])).toEqual({ key: "approval:e", label: "Waiting for approval…", live: true, wave: false });
    expect(live([pending, waiting], { question: true }).key).toBe("approval:e");
    expect(live([{ role: "approval", id: "ap", requestId: "q2", text: "Run rm -rf build" }])).toMatchObject({ label: "Waiting for approval…", wave: false });
    expect(live([waiting], { question: true })).toEqual({ key: "question", label: "Asking a question…", live: true, wave: false });
  });

  it("says what a thinking turn waits on when commands run in the background", () => {
    expect(live([thought("t")], { background: { tasks: ["npm test"] } })).toMatchObject({ label: "Background command · npm test…", wave: true });
    expect(live([thought("t")], { background: { tasks: 2 } }).label).toBe("2 background commands…");
    expect(live([shell("x", "sleep 5")], { background: { tasks: 1 } }).label).toBe("Running command…");
  });

  // Owner report 2026-10-23: an agent waiting on the reviewer it backgrounded read "Done". Defects:
  // the agent's own subagents read as commands or tasks, the counts by kind are lost, or the
  // titles the harness gave the work don't show.
  it("names background work by kind, with its titles", () => {
    const label = (work: BackgroundWork) => backgroundWaitStatus(work).label;
    expect(label({ tasks: ["Review the change"], agents: 1 })).toBe("Background agent · Review the change…");
    expect(label({ tasks: ["Review", "Fork: audit"], agents: 2 })).toBe("2 background agents · Review, Fork: audit…");
    expect(label({ tasks: ["Review", "pnpm check", "cargo test"], agents: 1 })).toBe("1 background agent, 2 commands · Review, pnpm check, cargo test…");
    expect(label({ tasks: ["Review", "pnpm check"], agents: 1 })).toBe("1 background agent, 1 command · Review, pnpm check…");
    expect(label({ tasks: 1, agents: 1 })).toBe("Background agent…");
    expect(label({ tasks: 1, agents: 4 })).toBe("Background agent…");
    expect(label({ tasks: 3 })).toBe("3 background commands…");
    expect(backgroundWaitStatus({ tasks: 1 })).toEqual({ key: "background", label: "Background command…", live: true, wave: true });
  });

  // Owner ruling 2026-10-23 (backend D278). Defect: a status line can't tell work by the agent's
  // own subagents (working) from only commands (background), so a row reads one as the other.
  it("keys work with the agent's own subagents apart from only commands", () => {
    expect(backgroundWaitStatus({ tasks: ["Review", "pnpm dev"], agents: 1 }).key).toBe("background-agents");
    expect(backgroundWaitStatus({ tasks: ["pnpm dev"], agents: 0 }).key).toBe("background");
  });

  it("keeps the provider's todo call out of the status", () => {
    expect(live([thought("t"), tool("todo", "TodoWrite", { kind: "tasks" })]).label).toBe("Thinking…");
  });
});

// Owner 2026-10-15: Overview counted five runs a finished turn left open, while one ran. Defects:
// an earlier turn's open call counts as running, the latest turn's live one is missed, a session
// that stopped working keeps counting, a background run of an earlier turn reads as stopped, or a
// call still waiting on approval counts as a run.
describe("builtinSubagents", () => {
  const turn = (id: string): SubagentStep => ({ id, type: "turn" });
  const call = (id: string, title: string, kind: string, status: string, approval?: { decided?: string }): SubagentStep =>
    ({ id, type: "call", call: { title, kind, status, ...(approval ? { approval } : {}) } });
  const steps = [
    turn("u1"), call("stale", "Task: stale", "task", "in_progress"),
    turn("u2"), call("live", "Task: live", "task", "in_progress"), call("done", "Task: done", "task", "completed"),
    call("sh", "npm test", "execute", "in_progress"), call("ask", "Task: ask", "task", "pending", {}),
  ];
  const read = (working: boolean, background?: string[]) => builtinSubagents(steps, (step) => step, working, background);

  it("runs only the latest turn's open calls while the session works", () => {
    const { runs, live } = read(true);
    expect(runs.map((step) => step.id)).toEqual(["stale", "live", "done"]);
    expect([...live]).toEqual(["live"]);
    expect(read(false).live.size).toBe(0);
  });

  it("runs an earlier turn's open call while the harness lists it as background work", () => {
    expect([...read(true, ["Task: stale"]).live].sort()).toEqual(["live", "stale"]);
    expect([...read(false, ["Task: stale"]).live]).toEqual(["stale"]);
  });
});

describe("wakeLine", () => {
  // Backend W10. Defects: a wake line spilling the summary's later lines, or naming a finished task for a harness wake.
  it("says what finished in one line, or that the agent continued", () => {
    expect(wakeLine({ reason: "background", summary: "Background command \"pnpm test\" failed (exit code 1)\nFAIL src/a.test.ts" }))
      .toBe("Background task finished · Background command \"pnpm test\" failed (exit code 1)");
    expect(wakeLine({ reason: "background", summary: "  " })).toBe("Background task finished");
    expect(wakeLine({ reason: "background", summary: null })).toBe("Background task finished");
    expect(wakeLine({ reason: "harness", summary: "ignored" })).toBe("Agent continued");
    expect(wakeLine({ reason: "unknown" })).toBe("Agent continued");
  });
});

  // Model-fallback plan D398. Defect: a fallback continue reads as "Agent continued", hiding which model failed and which took over.
  it("says which model took over after a fallback", () => {
    expect(wakeLine({ reason: "fallback", summary: "Claude Sonnet 5 is overloaded. Continued on GPT-5." }))
      .toBe("Claude Sonnet 5 is overloaded. Continued on GPT-5.");
    expect(wakeLine({ reason: "fallback" })).toBe("Continued on a fallback model");
  });

describe("workStatus once settled", () => {
  // Defect: wording that drifts from monocode's `workSummaryLine` (transcriptActivity.ts:993-1072).
  it("summarizes the turn in monocode's words, one clause per kind in first-done order", () => {
    const turn: Block[] = [
      { role: "user", id: "u", text: "Fix the refresh" },
      thought("t"),
      read("r1", "/repo/src/store.ts"), read("r2", "/repo/src/refresh.ts"), read("r3", "/repo/src/store.ts"),
      edit("e1", "/repo/src/refresh.ts"),
      shell("x1", "pnpm test"), shell("x2", "pnpm lint"), shell("x3", "git diff"),
      prose("p"),
    ];
    expect(workStatus(workItemsOfBlocks(turn), { live: false })).toEqual({ key: "summary", label: "Read 2 files · Edited refresh.ts · Ran 3 commands", live: false, wave: false });
    expect(workSummaryLine(workItemsOfBlocks([search("s", "x"), read("r", "a.ts"), agent("a", "Agent check", "completed")]))).toBe("Explored the project · Ran a subagent");
    expect(workSummaryLine(workItemsOfBlocks([search("s", "x"), agent("a", "Agent one", "completed"), agent("b", "Agent two", "completed")]))).toBe("Searched the project · Ran 2 subagents");
    expect(workSummaryLine(workItemsOfBlocks([tool("m", "mcp__x", { kind: "other" }), { role: "system", id: "n", text: "Check this", interjection: { customType: "advisor" } }]))).toBe("Ran a tool · 1 note");
    expect(workSummaryLine(workItemsOfBlocks([shell("x", "pnpm dev"), shell("bg", "pnpm dev", { status: "in_progress", background: true })]), true)).toBe("Running in background");
    expect(workSummaryLine(workItemsOfBlocks([{ role: "user", id: "u", text: "Hi" }, prose("p")]))).toBe("Thought");
    expect(workSummaryLine(workItemsOfBlocks([{ role: "system", id: "s", text: "Compacted" }]))).toBe("Status update");
  });

  it("puts a failed subagent first (transcriptActivity.ts:769-778)", () => {
    expect(workStatus(workItemsOfBlocks([read("r", "a.ts"), agent("a", "Agent check", "failed")]), { live: false }).label).toBe("Subagent failed");
    expect(workStatus(workItemsOfBlocks([agent("a", "Agent one", "failed"), agent("b", "Agent two", "error")]), { live: false }).label).toBe("2 subagents failed");
  });
});

describe("StatusTicker", () => {
  const status = (key: string, isLive = true): WorkStatus => ({ key, label: key, live: isLive, wave: isLive });
  beforeEach(() => { vi.useFakeTimers(); vi.setSystemTime(0); });
  afterEach(() => { vi.useRealTimers(); });

  // Defect: a fast tool call flickering past because the hold time was skipped.
  it("holds a live status for WORK_HOLD_MS, then ticks the latest one in and drops the old after WORK_TICK_MS", () => {
    const ticker = new StatusTicker(status("a"));
    const seen: string[] = [];
    ticker.subscribe(() => seen.push(`${ticker.read().previous?.key ?? "-"}>${ticker.read().current.key}`));
    vi.advanceTimersByTime(100);
    ticker.push(status("b"), false);
    ticker.push(status("c"), false);
    vi.advanceTimersByTime(WORK_HOLD_MS - 101);
    expect(ticker.read().current.key).toBe("a");
    vi.advanceTimersByTime(1);
    expect(ticker.read()).toMatchObject({ current: { key: "c" }, previous: { key: "a" }, sequence: 1 });
    vi.advanceTimersByTime(WORK_TICK_MS);
    expect(ticker.read()).toMatchObject({ current: { key: "c" }, previous: null, sequence: 1 });
    expect(seen).toEqual(["a>c", "->c"]);
  });

  it("lets a settled summary in once the moving tick ends, without the hold", () => {
    const ticker = new StatusTicker(status("a"));
    vi.advanceTimersByTime(WORK_HOLD_MS);
    ticker.push(status("b"), false);
    expect(ticker.read().current.key).toBe("b");
    vi.advanceTimersByTime(100);
    ticker.push(status("summary", false), false);
    vi.advanceTimersByTime(WORK_TICK_MS - 101);
    expect(ticker.read().current.key).toBe("b");
    vi.advanceTimersByTime(1);
    expect(ticker.read()).toMatchObject({ current: { key: "summary" }, previous: { key: "b" } });
  });

  it("drops a pending status that the shown one catches up with", () => {
    const ticker = new StatusTicker(status("a"));
    ticker.push(status("b"), false);
    ticker.push(status("a"), false);
    vi.advanceTimersByTime(WORK_HOLD_MS * 2);
    expect(ticker.read()).toMatchObject({ current: { key: "a" }, sequence: 0 });
  });

  it("swaps at once with nothing pushed out under reduced motion", () => {
    const ticker = new StatusTicker(status("a"));
    ticker.push(status("b"), true);
    expect(ticker.read()).toMatchObject({ current: { key: "b" }, previous: null, sequence: 1 });
  });
});

describe("HeldIds", () => {
  beforeEach(() => { vi.useFakeTimers(); vi.setSystemTime(0); });
  afterEach(() => { vi.useRealTimers(); });

  // Defect: the agents bubble swaps its mascots on every list update while agents work.
  it("holds a shown set for WORK_HOLD_MS, then shows the latest set", () => {
    const held = new HeldIds(["a", "b", "c"]);
    vi.advanceTimersByTime(WORK_HOLD_MS);
    held.push(["d", "a", "b"], false);
    expect(held.read().current).toEqual(["d", "a", "b"]);
    vi.advanceTimersByTime(100);
    held.push(["e", "d", "a"], false);
    held.push(["f", "d", "a"], false);
    vi.advanceTimersByTime(WORK_HOLD_MS - 101);
    expect(held.read().current).toEqual(["d", "a", "b"]);
    vi.advanceTimersByTime(1);
    expect(held.read().current).toEqual(["f", "d", "a"]);
    held.push(["f", "d", "a"], false);
    expect(held.read().sequence).toBe(2);
  });
});
