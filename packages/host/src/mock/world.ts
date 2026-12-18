import type { ScenarioName } from "./scenario";

/** The fixture world every mock domain shares, so sessions, files, Git and worktrees agree on ids and paths. */

export const HOME = "/Users/demo";

export interface WorldWorktree {
  readonly path: string;
  readonly branch: string;
  readonly isMain: boolean;
}

export interface WorldProject {
  readonly id: string;
  readonly name: string;
  readonly cwd: string;
  /** Absent when the folder is not a Git repository. */
  readonly worktrees?: readonly WorldWorktree[];
}

const DEMO: readonly WorldProject[] = [
  {
    id: "project-minicode",
    name: "minicode",
    cwd: `${HOME}/code/minicode`,
    worktrees: [
      { path: `${HOME}/code/minicode`, branch: "main", isMain: true },
      { path: `${HOME}/code/minicode-worktrees/sidebar-polish`, branch: "ui/sidebar-polish", isMain: false },
    ],
  },
  {
    id: "project-atlas",
    name: "atlas-api",
    cwd: `${HOME}/code/atlas-api`,
    worktrees: [{ path: `${HOME}/code/atlas-api`, branch: "main", isMain: true }],
  },
  {
    id: "project-notes",
    name: "field-notes",
    cwd: `${HOME}/writing/field-notes`,
  },
];

const LONG = "an-unreasonably-long-project-name-that-outgrows-every-sidebar-and-title-bar";

const STRESS: readonly WorldProject[] = [
  ...DEMO,
  {
    id: "project-long",
    name: LONG,
    cwd: `${HOME}/code/clients/archive/2026/${LONG}`,
    worktrees: [
      { path: `${HOME}/code/clients/archive/2026/${LONG}`, branch: "main", isMain: true },
      {
        path: `${HOME}/code/clients/archive/2026/${LONG}-worktrees/feature-with-a-very-long-branch-name`,
        branch: "feature/with-a-very-long-branch-name-that-keeps-going-past-the-picker",
        isMain: false,
      },
    ],
  },
];

export const WORLD: Readonly<Record<ScenarioName, readonly WorldProject[]>> = {
  demo: DEMO,
  agents: DEMO,
  empty: [],
  stress: STRESS,
};

/** The mock remote machine's home; its projects are served when a call's `env` names that machine. */
export const REMOTE_HOME = "/home/demo";

const REMOTE: readonly WorldProject[] = [
  {
    id: "project-remote-gateway",
    name: "api-gateway",
    cwd: `${REMOTE_HOME}/src/api-gateway`,
    worktrees: [{ path: `${REMOTE_HOME}/src/api-gateway`, branch: "main", isMain: true }],
  },
];

export const REMOTE_WORLD: Readonly<Record<ScenarioName, readonly WorldProject[]>> = {
  demo: REMOTE,
  agents: REMOTE,
  empty: [],
  stress: REMOTE,
};
