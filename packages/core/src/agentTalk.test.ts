import { describe, expect, it } from "vitest";
import { hasMoreLines, talkPreview, talkTone, withoutDoneStatus, withoutModelSuffix } from "./agentTalk";

describe("an agent's message in its bubble", () => {
  it.each([
    ["Status: DONE.\nAll nine moves are in.", "All nine moves are in."],
    ["**Status:** DONE\n\nMerged.", "Merged."],
    ["## Status: `DONE`\nMerged.", "Merged."],
    ["Status: DONE. Merged.", "Merged."],
    ["status: done", ""],
  ])("drops a plain done status from %j", (body, left) => {
    expect(withoutDoneStatus(body)).toBe(left);
  });

  it.each([
    "Status: BLOCKED\nNo disk space.",
    "Status: DONE_WITH_CONCERNS\nOne test is flaky.",
    "Status: DONE with concerns. One test is flaky.",
    "Status: DONE, but nothing is committed.",
    "The status is done.",
    "Статус: готово",
  ])("keeps a status that says more, such as %j", (body) => {
    expect(withoutDoneStatus(body)).toBe(body);
  });

  it.each([
    ["\n\nLetters are committed.\nMore.", "Letters are committed."],
    ["## **Summary** of `walk`\ntext", "Summary of walk"],
    ["---\n- [x] See [the plan](docs/plan.md) first", "See the plan first"],
    ["| a | b |\n|---|---|\n\nBoth pass.", "Both pass."],
    ["```rust\nfn main() {}\n```\nIt compiles.", "It compiles."],
    ["```\ncargo test\n```", "cargo test"],
    ["Use items[0] and [a](b", "Use items[0] and [a](b"],
    ["Keep snake_case * 2", "Keep snake_case * 2"],
    ["", ""],
  ])("previews %j by its first readable line", (body, line) => {
    expect(talkPreview(body)).toBe(line);
  });

  it("has more only past its first line of words", () => {
    expect(hasMoreLines("One line.\n\n")).toBe(false);
    expect(hasMoreLines("One line.\n\nTwo.")).toBe(true);
  });

  it.each([
    ["More magic pets (Opus High)", "More magic pets"],
    ["Review (GPT 5.6 xhigh)", "Review"],
    ["Fix parser (second pass)", "Fix parser (second pass)"],
    ["Fix parser (high)", "Fix parser (high)"],
    ["(Opus High)", "(Opus High)"],
  ])("names the sender of %j without its model and effort", (title, name) => {
    expect(withoutModelSuffix(title)).toBe(name);
  });

  it.each([
    ["outcome", "settled", "done"],
    ["outcome", "failed", "failed"],
    ["outcome", "interrupted", "stopped"],
    ["attention", "question", "message"],
    ["message", undefined, "message"],
  ] as const)("reads a %s with status %s as %s", (kind, status, tone) => {
    expect(talkTone({ kind, status })).toBe(tone);
  });
});
