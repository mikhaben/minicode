import type { Command } from "@minicode/protocol";
import { localWorld, type FixtureWorld } from "./worldDescriptor";
import type { ScenarioName } from "./scenario";
export function commandFixtures(scenario: ScenarioName, world: FixtureWorld = localWorld(scenario)): Command[] {
  return [
    { kind: "native", source: "claude", name: "Compact", invocation: "compact", description: "Compact the conversation context." },
    ...world.projects.map(project => ({ kind: "file" as const, source: "claude", name: "Review", invocation: "review", description: "Review the current change.", path: `${project.cwd}/.agents/skills/review/SKILL.md`, scope: "project" as const })),
  ];
}
