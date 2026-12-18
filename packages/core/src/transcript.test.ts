import { expect, it } from "vitest";
import { stoppedBeforeSending, turnCopyText, turnNoteBlockId } from "./transcript";

it("only calls a stopped turn unsent when neither dispatch nor acceptance happened", () => {
  expect(stoppedBeforeSending({ state: "stopped" })).toBe(true);
  expect(stoppedBeforeSending({ state: "stopped", dispatchedAt: 1 })).toBe(false);
  expect(stoppedBeforeSending({ state: "stopped", acceptedAt: 1 })).toBe(false);
  expect(stoppedBeforeSending({ state: "running" })).toBe(false);
  expect(stoppedBeforeSending({ state: "interrupted" })).toBe(false);
  expect(stoppedBeforeSending(undefined)).toBe(false);
});

it("copies only readable assistant/tasks text and anchors on its last contributor", () => {
  const blocks = [
    { id: "user", role: "user", text: "not copied" },
    { id: "prose", role: "assistant", text: "  One\r\nTwo\rThree  " },
    { id: "future", role: "future", text: "not copied" },
    { id: "tasks", role: "tasks", text: "  [x] Done\r\n[ ] Next  " },
    { id: "blank", role: "assistant", text: " \r\n " },
    { id: "missing", role: "assistant" },
    { id: "object", role: "tasks", text: { body: "not text" } },
    { id: "null", role: "assistant", text: null },
    { id: "number", role: "tasks", text: 42 },
  ] as const;
  expect(turnCopyText(blocks)).toBe("One\nTwo\nThree\n\n[x] Done\n[ ] Next");
  expect(turnNoteBlockId(blocks)).toBe("tasks");
  expect(turnCopyText(blocks.slice(4))).toBe("");
  expect(turnNoteBlockId(blocks.slice(4))).toBeUndefined();
  expect(turnCopyText([])).toBe("");
  expect(turnNoteBlockId([])).toBeUndefined();
});
