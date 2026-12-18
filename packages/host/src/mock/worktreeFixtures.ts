import type { ScenarioName } from "./scenario";
import { localWorld, type FixtureWorld } from "./worldDescriptor";
import { wire } from "./wire";

export function worktreeFixtures(scenario: ScenarioName, world: FixtureWorld = localWorld(scenario)) {
  const worktrees = world.projects.flatMap(project => project.worktrees?.map(tree => ({ projectId: project.id, ...wire("Worktree", { path: tree.path, branch: tree.branch, head: (tree.isMain ? "a" : "b").repeat(40), isMain: tree.isMain, locked: false, prunable: false, missing: false, dirty: true, unpushed: 0, sessionIds: [] }) })) ?? []);
  wire("WorktreeList", { worktrees: worktrees.map(({ projectId: _projectId, ...tree }) => tree), defaultRoot: null, projectPath: null });
  return worktrees;
}
