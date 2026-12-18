import { HARNESSES, type HarnessId } from "./labels";
import type { FileSkill, Skill, SkillScope } from "./skills";

/** The label over each scope's skills, wherever the apps list them by scope. */
export const SKILL_GROUP_TITLE: Record<SkillScope, string> = {
  user: "Global skills",
  project: "Project skills",
};

export type SkillGroup = { scope: SkillScope; title: string; skills: FileSkill[] };

/** A catalog's file skills under Global skills, then Project skills, each by name; a scope without skills has no group. */
export function skillGroups(skills: readonly Skill[]): SkillGroup[] {
  const files = skills
    .filter((skill): skill is FileSkill => skill.kind === "file")
    .sort((a, b) => a.name.localeCompare(b.name));
  return (["user", "project"] as const)
    .map((scope) => ({ scope, title: SKILL_GROUP_TITLE[scope], skills: files.filter((skill) => skill.scope === scope) }))
    .filter((group) => group.skills.length > 0);
}

/** The CLIs that load a skill, in the apps' harness order. */
export function skillHarnesses(skill: FileSkill): HarnessId[] {
  return HARNESSES.filter((harness) => skill.harnesses.includes(harness));
}
