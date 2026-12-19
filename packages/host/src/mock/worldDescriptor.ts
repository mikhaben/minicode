import type { HostSession } from "@minicode/protocol";
import type { ScenarioName } from "./scenario";
import type { TurnScript } from "./turnScript";
import { HOME, WORLD, REMOTE_HOME, REMOTE_WORLD, type WorldProject } from "./world";

export interface FixtureWorld {
  readonly environmentId: string;
  /** Another machine's world, with its own logins, usage, CLIs and settings. */
  readonly remote: boolean;
  readonly home: string;
  readonly projects: readonly WorldProject[];
  readonly visuals?: true;
  readonly script?: (session: HostSession, text: string) => TurnScript;
}
export function localWorld(scenario: ScenarioName): FixtureWorld {
  return { environmentId: "mock-local", remote: false, home: HOME, projects: WORLD[scenario] };
}
export function remoteWorld(scenario: ScenarioName, environmentId = "mock-remote"): FixtureWorld {
  return { environmentId, remote: true, home: REMOTE_HOME, projects: REMOTE_WORLD[scenario] };
}
