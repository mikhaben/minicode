import type { GitCommit, GitCommitter, GitPr } from "@minicode/protocol";
import type { FileTree } from "./fileWorld";
import type { ScenarioName } from "./scenario";
import { localWorld, type FixtureWorld } from "./worldDescriptor";
import { wire } from "./wire";

export const DEMO_AUTHOR_EMAIL = "demo@example.com";
const DEMO_BODY = "Explain how a change moves from a branch to main:\nreview first, then merge.\n\nCo-authored-by: Demo Developer <demo@example.com>";
export const DEMO_AUTHORS: Record<string, { login: string; avatarUrl: string }> = {
  [DEMO_AUTHOR_EMAIL]: {
    login: "demo-developer",
    avatarUrl:
      "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==",
  },
};

export type GitVersion =
  | { kind: "text"; content: string }
  | { kind: "binary"; bytes: number[]; size: number };
export type GitFiles = Record<string, GitVersion>;
export interface GitRevision {
  before: GitFiles;
  after: GitFiles;
  message: string;
  committer?: GitCommitter;
}
export interface GitRepository {
  projectId: string;
  root: string;
  branch: string | null;
  head: string;
  headFiles: GitFiles;
  index: GitFiles;
  history: GitCommit[];
  revisions: Record<string, GitRevision>;
  branches: string[];
  upstream: string | null;
  ahead: number;
  behind: number;
  gh: boolean;
  pr: GitPr | null;
}
export interface GitState {
  repositories: Record<string, GitRepository>;
  runningCwds: Set<string>;
  sequence: number;
}

export function workingFiles(tree: FileTree, root: string): GitFiles {
  return Object.fromEntries(
    Object.entries(tree).flatMap(([path, node]) => {
      if (
        !path.startsWith(`${root}/`) ||
        node.kind === "directory" ||
        node.entry.ignored
      )
        return [];
      const version: GitVersion =
        node.kind === "text"
          ? { kind: "text", content: node.content }
          : { kind: "binary", bytes: node.bytes, size: node.size };
      return [[path.slice(root.length + 1), structuredClone(version)]];
    }),
  );
}

const templates = new WeakMap<FileTree, GitState>();
export function gitWorld(scenario: ScenarioName, files: FileTree, world: FixtureWorld = localWorld(scenario)): GitState {
  const existing = templates.get(files);
  if (existing) return existing;
  const state: GitState = {
    repositories: {},
    runningCwds: new Set(),
    sequence: 4,
  };
  wire("GitHistory", { commits: [] });
  for (const project of world.projects) {
    if (!project.worktrees) continue;
    const branches = [...new Set(project.worktrees.map((tree) => tree.branch))];
    const shas = [
      "a".repeat(40),
      "b".repeat(40),
      "c".repeat(40),
      "d".repeat(40),
    ];
    const history = wire("GitHistory", {
      head: shas[0],
      commits: [
        {
          sha: shas[0],
          shortSha: "aaaaaaa",
          parents: [shas[1], shas[2]],
          author: "Demo Developer",
          authorEmail: DEMO_AUTHOR_EMAIL,
          timestamp: 1791450000,
          subject: `Merge ${project.name} updates`,
          refs: [
            { name: "main", kind: "local" },
            { name: "origin/main", kind: "remote" },
          ],
          head: true,
        },
        {
          sha: shas[1],
          shortSha: "bbbbbbb",
          parents: [shas[3]],
          author: "Demo Developer",
          authorEmail: DEMO_AUTHOR_EMAIL,
          timestamp: 1791449900,
          subject: "Improve workspace files",
          refs: branches
            .filter((branch) => branch !== "main")
            .map((name) => ({ name, kind: "local" })),
          head: false,
        },
        {
          sha: shas[2],
          shortSha: "ccccccc",
          parents: [shas[3]],
          author: "Riley Reviewer",
          authorEmail: "riley@example.com",
          timestamp: 1791449800,
          subject: "Document the workflow",
          refs: [
            { name: "docs/workflow", kind: "local" },
            { name: "v0.2.0", kind: "tag" },
            { name: "origin/review", kind: "remote" },
          ],
          head: false,
        },
        {
          sha: shas[3],
          shortSha: "ddddddd",
          parents: [],
          author: "Demo Developer",
          authorEmail: DEMO_AUTHOR_EMAIL,
          timestamp: 1791449700,
          subject: `Initialize ${project.name}`,
          refs: [{ name: "v0.1.0", kind: "tag" }],
          head: false,
        },
      ],
    }).commits;
    const revisions: Record<string, GitRevision> = {};
    for (const worktree of project.worktrees) {
      const working = workingFiles(files, worktree.path);
      const headFiles = structuredClone(working);
      headFiles["README.md"] = {
        kind: "text",
        content: `# ${project.name}\n\nWorkspace documentation.\n`,
      };
      headFiles["src/main.ts"] = {
        kind: "text",
        content: 'console.log("Hello, Minicode!");\n',
      };
      headFiles["src/obsolete.ts"] = {
        kind: "text",
        content: "export const obsolete = true;\n",
      };
      headFiles["src/removed.ts"] = {
        kind: "text",
        content: "export const removed = true;\n",
      };
      delete headFiles["package.json"];
      delete headFiles["assets/archive.bin"];
      headFiles["assets/logo.png"] = { kind: "binary", bytes: [0], size: 1 };
      headFiles["assets/over-preview-limit.bin"] = {
        kind: "binary",
        bytes: [1],
        size: 26214401,
      };
      if (scenario === "stress")
        for (const relative of Object.keys(headFiles))
          if (relative.startsWith("generated/")) delete headFiles[relative];
      const index = structuredClone(headFiles);
      index["README.md"] = structuredClone(working["README.md"]);
      index["package.json"] = structuredClone(working["package.json"]);
      delete index["src/obsolete.ts"];
      const detached = scenario === "stress" && project.id === "project-atlas";
      const previousFiles = structuredClone(headFiles);
      previousFiles["README.md"] = {
        kind: "text",
        content: `# ${project.name}\n\nInitial documentation.\n`,
      };
      previousFiles["src/main.ts"] = {
        kind: "text",
        content: 'console.log("Workspace ready.");\n',
      };
      if (worktree.isMain)
        Object.assign(
          revisions,
          Object.fromEntries(
            shas.map((sha) => [
              sha,
              {
                before: structuredClone(previousFiles),
                after: structuredClone(headFiles),
                message: history.find((commit) => commit.sha === sha)!.subject + (sha === shas[2] ? `\n\n${DEMO_BODY}` : ""),
                ...(sha === shas[2] ? { committer: { name: "Demo Developer", email: DEMO_AUTHOR_EMAIL, timestamp: 1791449850 } } : {}),
              },
            ]),
          ),
        );
      state.repositories[worktree.path] = {
        projectId: project.id,
        root: worktree.path,
        branch: detached ? null : worktree.branch,
        head: worktree.isMain ? shas[0] : shas[1],
        headFiles,
        index,
        history,
        branches,
        revisions,
        upstream: scenario === "stress" ? null : `origin/${worktree.branch}`,
        ahead: 0,
        behind: worktree.isMain ? 0 : 1,
        gh: scenario !== "stress",
        pr:
          (scenario === "demo" || scenario === "agents") && !worktree.isMain
            ? wire("GitPr", {
                number: 42,
                title: "Polish the sidebar",
                url: "https://github.com/demo/minicode/pull/42",
                state: "open",
              })
            : null,
      };
    }
  }
  templates.set(files, state);
  return state;
}
