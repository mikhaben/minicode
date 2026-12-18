import { describe, expect, it } from "vitest";
import type { Block } from "@minicode/protocol";
import { latestTaskList, taskListCounts, taskListProgressLabel, taskListText, taskListWindow, type TaskListItem } from "./taskList";

describe("task lists", () => {
  it("keeps a searchable text representation", () => {
    const items = [
      { text: "Inspect", status: "completed" as const },
      { text: "Implement", status: "in_progress" as const },
      { text: "Verify", status: "pending" as const },
    ];
    expect(taskListText(items)).toBe("[x] Inspect\n[~] Implement\n[ ] Verify");
  });

  it("summarizes progress without counting cancelled tasks", () => {
    expect(
      taskListProgressLabel([
        { text: "One", status: "completed" },
        { text: "Two", status: "cancelled" },
      ]),
    ).toBe("Complete");
    expect(
      taskListProgressLabel([
        { text: "One", status: "completed" },
        { text: "Two", status: "pending" },
      ]),
    ).toBe("1 of 2");
  });
});

describe("the session's current task list", () => {
  const tasks = (id: string, texts: string[], explanation?: string): Block =>
    ({ id, role: "tasks", text: "", items: texts.map((text) => ({ text, status: "pending" })), ...(explanation ? { explanation } : {}) }) as Block;

  it("is the last tasks block, after any later message", () => {
    const blocks: Block[] = [
      tasks("t1", ["old"]),
      { id: "a1", role: "assistant", text: "working" } as Block,
      tasks("t2", ["new one", "new two"], "Plan"),
      { id: "a2", role: "assistant", text: "still working" } as Block,
    ];
    expect(latestTaskList(blocks)).toEqual({
      items: [{ text: "new one", status: "pending" }, { text: "new two", status: "pending" }],
      explanation: "Plan",
    });
  });

  it("is absent without a tasks block and drops items the wire could not decode", () => {
    expect(latestTaskList([{ id: "a1", role: "assistant", text: "hi" } as Block])).toBeUndefined();
    const block = { id: "t", role: "tasks", text: "", items: [{ text: "kept", status: "completed" }, { text: "odd", status: "unknown" }] } as Block;
    expect(latestTaskList([block])).toEqual({ items: [{ text: "kept", status: "completed" }] });
  });

  it("keeps a list through a steer but drops it when the next turn has no tasks", () => {
    const first = { id: "u1", role: "user", text: "Build", turn: { runId: "r1", state: "running" } } as Block;
    const list = tasks("k1", ["Compile"]);
    const steer = { id: "s1", role: "user", text: "Also review" } as Block;
    expect(latestTaskList([first, list, steer])?.items[0].text).toBe("Compile");
    const next = { id: "u2", role: "user", text: "Explain", turn: { runId: "r2", state: "running" } } as Block;
    expect(latestTaskList([first, list, next, { id: "a", role: "assistant", text: "Sure" } as Block])).toBeUndefined();
  });

  it("counts every state", () => {
    expect(taskListCounts([
      { text: "a", status: "completed" },
      { text: "b", status: "completed" },
      { text: "c", status: "in_progress" },
      { text: "d", status: "cancelled" },
    ])).toEqual({ completed: 2, in_progress: 1, cancelled: 1, pending: 0 });
  });
});

describe("a long task list's fold", () => {
  const list = (current: number, length: number): TaskListItem[] =>
    Array.from({ length }, (_, index) => ({
      text: `step ${index}`,
      status: index < current ? "completed" : index === current ? "in_progress" : "pending",
    }));

  it("shows a list of six whole", () => {
    expect(taskListWindow(list(3, 6))).toEqual({ start: 0, end: 6, earlier: 0, later: 0 });
  });

  it("shows three rows around the current step of a longer list", () => {
    expect(taskListWindow(list(4, 9))).toEqual({ start: 3, end: 6, earlier: 3, later: 3 });
  });

  it("keeps three rows at either end", () => {
    expect(taskListWindow(list(0, 8))).toEqual({ start: 0, end: 3, earlier: 0, later: 5 });
    expect(taskListWindow(list(8, 8).map((item) => ({ ...item, status: "completed" as const })))).toEqual({ start: 5, end: 8, earlier: 5, later: 0 });
  });

  it("centres on the next pending step when nothing is in progress", () => {
    const items = list(9, 9).map((item, index) => ({ ...item, status: index < 5 ? ("completed" as const) : ("pending" as const) }));
    expect(taskListWindow(items)).toEqual({ start: 4, end: 7, earlier: 4, later: 2 });
  });
});
