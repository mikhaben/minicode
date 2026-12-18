import { wire } from "../../wire";
import { HOME, WORLD } from "../../world";
export const catalog = wire("SkillList", { skills: [
  { name: "design", description: "Build interfaces that match the product's design language.", path: `${WORLD.demo[0]!.cwd}/.agents/skills/design/SKILL.md`, scope: "project", harnesses: ["codex", "opencode", "pi"] },
  { name: "review", description: "Review changes for correctness and meaningful regression coverage.", path: `${HOME}/.agents/skills/review/SKILL.md`, scope: "user", harnesses: ["codex", "opencode", "pi"] },
  { name: "test", description: "Run focused tests and investigate failures.", path: `${HOME}/.claude/skills/test/SKILL.md`, scope: "user", harnesses: ["claude", "opencode"] },
], truncated: false });
