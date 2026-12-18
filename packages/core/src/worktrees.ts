/**
 * A new worktree's temporary branch, `mc/` and 8 lowercase letters or digits (the form
 * `sessions.create` accepts as `autoWorktreeBranch`); the session's first message names it later.
 */
export function temporaryWorktreeBranchName(id: string = crypto.randomUUID()): string {
  const token = id
    .replace(/[^a-zA-Z0-9]/g, "")
    .slice(0, 8)
    .toLowerCase();
  return `mc/${token || Date.now().toString(36)}`;
}

export const WORKTREE_NAMING_CHOICES = [
  { value: "static", label: "Static prefix" },
  { value: "semantic", label: "Semantic prefix" },
  { value: "custom", label: "Custom instructions" },
] as const;

export const WORKTREE_LOCAL_CHOICES = [
  { value: "any-local-files", label: "Any local files" },
  { value: "uncommitted-changes", label: "Uncommitted changes" },
  { value: "tracked-changes", label: "Edited tracked files" },
] as const;

export function worktreeLocalWarning(mode: string): string {
  if (mode === "any-local-files") return "Keeps ignored files, including .env and dependency folders.";
  if (mode === "tracked-changes") return "Deletes untracked and ignored files, including .env.";
  if (mode === "uncommitted-changes") return "Keeps edits and untracked files. Deletes ignored files, including .env.";
  return "Unknown local changes policy. Cleanup is blocked.";
}

export function worktreeDays(text: string, settled: boolean): { value: number | null } | { error: string } {
  const input = text.trim();
  if (input === "" || input.toLowerCase() === "off") return { value: null };
  if (!/^\d+$/.test(input)) return { error: "Enter whole days, or leave empty for Off." };
  const value = Number(input);
  const minimum = settled ? 0 : 1;
  if (value < minimum || value > 3650) return { error: `Enter ${minimum}–3650 days; asked for ${input}.` };
  return { value };
}

/** The days a cleanup rule starts at when its switch turns on; the user edits them after. */
export const WORKTREE_INACTIVE_DAYS_DEFAULT = 30;
export const WORKTREE_SETTLED_DAYS_DEFAULT = 7;
