import { isKnownBlock, type Block, type TasksBlock } from "@minicode/protocol";
import { latestTurnStart } from "./runningTurn";

/** A task list entry; the wire's `unknown` status is dropped before it gets here, as the desktop's mapper does. */
export type TaskListItem = { text: string; status: TaskListItemStatus };
export type TaskListItemStatus = "pending" | "in_progress" | "completed" | "cancelled";

export function taskListText(items: TaskListItem[]): string {
  return items
    .map((item) => `${taskListMark(item.status)} ${item.text}`)
    .join("\n");
}

export function taskListProgressLabel(items: TaskListItem[]): string {
  const completed = items.filter((item) => item.status === "completed").length;
  const actionable = items.filter((item) => item.status !== "cancelled").length;
  if (actionable > 0 && completed === actionable) return "Complete";
  return `${completed} of ${actionable || items.length}`;
}

function taskListMark(status: TaskListItemStatus): string {
  if (status === "completed") return "[x]";
  if (status === "in_progress") return "[~]";
  if (status === "cancelled") return "[-]";
  return "[ ]";
}

export type TaskList = { items: TaskListItem[]; explanation?: string };
export type TaskListCounts = Record<TaskListItemStatus, number>;

export function taskListItems(block: Pick<TasksBlock, "items">): TaskListItem[] {
  return block.items.flatMap((item): TaskListItem[] =>
    item.status === "unknown" ? [] : [{ text: item.text, status: item.status }],
  );
}

export function latestTaskList(blocks: readonly Block[]): TaskList | undefined {
  const start = latestTurnStart(blocks);
  for (let index = blocks.length - 1; index > start; index -= 1) {
    const block = blocks[index];
    if (!isKnownBlock(block) || block.role !== "tasks") continue;
    const items = taskListItems(block);
    return block.explanation ? { items, explanation: block.explanation } : { items };
  }
  return undefined;
}

export function taskListCounts(items: readonly TaskListItem[]): TaskListCounts {
  const counts: TaskListCounts = { pending: 0, in_progress: 0, completed: 0, cancelled: 0 };
  for (const item of items) counts[item.status] += 1;
  return counts;
}

export const TASK_LIST_FOLD = { above: 6, shown: 3 } as const;
export type TaskListWindow = { start: number; end: number; earlier: number; later: number };

export function taskListCurrentIndex(items: readonly TaskListItem[]): number {
  const working = items.findIndex((item) => item.status === "in_progress");
  if (working >= 0) return working;
  const next = items.findIndex((item) => item.status === "pending");
  return next >= 0 ? next : Math.max(items.length - 1, 0);
}

export function taskListWindow(items: readonly TaskListItem[]): TaskListWindow {
  if (items.length <= TASK_LIST_FOLD.above) return { start: 0, end: items.length, earlier: 0, later: 0 };
  const current = taskListCurrentIndex(items);
  const start = Math.min(Math.max(current - 1, 0), items.length - TASK_LIST_FOLD.shown);
  const end = start + TASK_LIST_FOLD.shown;
  return { start, end, earlier: start, later: items.length - end };
}
