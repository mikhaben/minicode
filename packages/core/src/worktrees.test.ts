import { expect, it } from "vitest";
import { temporaryWorktreeBranchName, worktreeDays, worktreeLocalWarning } from "./worktrees";

it("builds temporary worktree branch names", () => {
  expect(temporaryWorktreeBranchName("12345678-90ab-cdef-1234-567890abcdef")).toBe("mc/12345678");
  expect(temporaryWorktreeBranchName()).toMatch(/^mc\/[a-z0-9]{8}$/);
});

it("accepts Off and bounded whole retention days without silently rounding", () => {
  expect(worktreeDays("", false)).toEqual({ value: null });
  expect(worktreeDays("off", true)).toEqual({ value: null });
  expect(worktreeDays("0", true)).toEqual({ value: 0 });
  expect(worktreeDays("3650", false)).toEqual({ value: 3650 });
  for (const text of ["0", "-1", "1.5", "3651", "Infinity", "no"]) expect(worktreeDays(text, false)).toHaveProperty("error");
});

it("names ignored .env deletion for both modes that allow it", () => {
  expect(worktreeLocalWarning("uncommitted-changes")).toContain("Deletes ignored files, including .env");
  expect(worktreeLocalWarning("tracked-changes")).toContain("Deletes untracked and ignored files");
  expect(worktreeLocalWarning("any-local-files")).toContain("Keeps ignored files");
});
