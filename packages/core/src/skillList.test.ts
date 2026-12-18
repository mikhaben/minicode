import { expect, it } from "vitest";
import type { FileSkill, Skill } from "./skills";
import { mergeCatalog } from "./skills";
import { skillGroups, skillHarnesses } from "./skillList";

const skill = (name: string, scope: FileSkill["scope"], harnesses: string[] = []): FileSkill =>
  ({ kind: "file", name, description: "", invocation: name, path: `/${scope}/${name}/SKILL.md`, scope, harnesses }) as FileSkill;

// Defects: a project skill listed as global, a command listed as a skill, an empty group's label
// shown, or rows out of name order.
it("groups file skills as Global, then Project, by name, without an empty group", () => {
  const command: Skill = { kind: "app", name: "compact", description: "", invocation: "compact", source: "monocode" };
  expect(skillGroups([skill("review", "project"), skill("test", "user"), command, skill("blueprint", "user")])
    .map((group) => [group.title, group.skills.map((item) => item.name)]))
    .toEqual([["Global skills", ["blueprint", "test"]], ["Project skills", ["review"]]]);
  expect(skillGroups([skill("review", "project")]).map((group) => group.title)).toEqual(["Project skills"]);
  expect(skillGroups([])).toEqual([]);
});

// Defects: badges in the daemon's order instead of the apps' one order, or an id the apps can't
// name drawn as a badge.
it("names the CLIs that load a skill in the apps' harness order", () => {
  expect(skillHarnesses(skill("x", "user", ["pi", "claude", "someday", "codex"]))).toEqual(["claude", "codex", "pi"]);
  expect(skillHarnesses(skill("x", "user"))).toEqual([]);
});

// Coordinator (2026-10-13): a skill whose scope this app can't read must not vanish from Settings,
// whose phone page lists only global skills. Defect: an `unknown` scope read as a project's.
it("lists a skill whose scope this app can't read under Global skills", () => {
  const groups = skillGroups(mergeCatalog([
    { name: "later", description: "", path: "/x/later/SKILL.md", scope: "unknown", harnesses: ["pi"] },
    { name: "review", description: "", path: "/repo/review/SKILL.md", scope: "project", harnesses: ["claude"] },
  ]));
  expect(groups.map((group) => [group.title, group.skills.map((item) => item.name)])).toEqual([["Global skills", ["later"]], ["Project skills", ["review"]]]);
});
