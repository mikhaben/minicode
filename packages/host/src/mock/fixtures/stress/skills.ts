import { wire } from "../../wire";
import { HOME, WORLD } from "../../world";
export const catalog = wire("SkillList", { skills: Array.from({ length: 300 }, (_, i) => ({
  name: `review-${String(i).padStart(3, "0")}`,
  description: "A long description of the review process, including validation of edge cases and layout constraints.",
  path: `${i === 0 ? WORLD.stress[3]!.cwd : HOME}/.agents/skills/review-${i}/SKILL.md`,
  scope: i === 0 ? "project" as const : "user" as const, harnesses: ["codex", "opencode", "pi"],
})), truncated: true, maxSkills: 300 });
