import { expect, it } from "vitest";
import { normalizeObjective, objectivesLimitError } from "./objectives";

it("normalizes line endings before trimming Unicode White_Space, not BOM", () => {
  expect(normalizeObjective("\u0085 goal\r\nnext\rline \u2003")).toBe("goal\nnext\nline");
  expect(normalizeObjective("\ufeffgoal\ufeff")).toBe("\ufeffgoal\ufeff");
});

it("counts emoji as one character and reports the exact text limit", () => {
  expect(objectivesLimitError(["😀".repeat(8000)])).toBeNull();
  expect(objectivesLimitError(["😀".repeat(8000), "x"])).toBe("objectives_chars=8000, asked for 8001");
});

it("refuses empty text and the twenty-first objective", () => {
  expect(objectivesLimitError(["\u0085\r "])).toBe("objective text is empty");
  expect(objectivesLimitError(Array(20).fill("goal"))).toBeNull();
  expect(objectivesLimitError(Array(21).fill("goal"))).toBe("objectives_count=20, asked for 21");
});
