import type { GitCommit } from "@minicode/protocol";
import type { FileTree } from "../fileWorld";
import { DEMO_AUTHOR_EMAIL, workingFiles, type GitFiles, type GitRevision, type GitState } from "../gitWorld";
import { latest } from "../fixtures/demo/providers";
import type { MockSlices } from "../state";
import { HOME, type WorldProject } from "../world";
import { SHOWCASE_MODELS } from "./models";
import type { StoryProject } from "./story";

const DAY = 86_400;

export function showcaseProject(project: StoryProject): WorldProject {
  const cwd = `${HOME}/${project.folder}`, branch = project.worktree;
  return { id: project.id, name: project.name, cwd, worktrees: [{ path: cwd, branch: "main", isMain: true }, { path: `${cwd}-worktrees/${branch.slice(branch.indexOf("/") + 1)}`, branch, isMain: false }] };
}

function sources(project: StoryProject): Record<string, string> {
  const kind = (path: string) => path.slice(path.lastIndexOf("."));
  return Object.fromEntries([
    ["README.md", `# ${project.name}\n\n${project.commits[0]}.\n`],
    ...project.stories.filter((story) => kind(story.read) === kind(story.path)).map((story) => [story.read, story.before]),
    ...project.stories.map((story) => [story.path, story.before]),
  ]);
}

function folders(projects: readonly StoryProject[]): FileTree {
  const tree: FileTree = {};
  const name = (path: string) => path.slice(path.lastIndexOf("/") + 1) || "/";
  const directory = (path: string) => {
    if (tree[path]) return;
    if (path !== "/") directory(path.slice(0, path.lastIndexOf("/")) || "/");
    tree[path] = { kind: "directory", mtimeMs: 0, entry: { name: name(path), path, isDir: true, ignored: false } };
  };
  directory(HOME);
  for (const project of projects) for (const { path: root } of showcaseProject(project).worktrees!) {
    for (const [relative, content] of Object.entries(sources(project))) {
      const path = `${root}/${relative}`;
      directory(path.slice(0, path.lastIndexOf("/")));
      tree[path] = { kind: "text", content, mtimeMs: 0, entry: { name: name(path), path, isDir: false, ignored: false } };
    }
  }
  return tree;
}

function sha(text: string): string {
  let hash = 2166136261, digest = "";
  while (digest.length < 40) {
    for (const char of `${text}${digest}`) hash = Math.imul(hash ^ char.charCodeAt(0), 16777619) >>> 0;
    digest += hash.toString(16).padStart(8, "0");
  }
  return digest;
}

function repositories(projects: readonly StoryProject[], files: FileTree, nowMs: number): GitState {
  const state: GitState = { repositories: {}, runningCwds: new Set(), sequence: 0 };
  for (const [order, project] of projects.entries()) {
    const { worktrees } = showcaseProject(project), shas = project.commits.map((subject) => sha(`${project.id} ${subject}`));
    const history = project.commits.map((subject, index): GitCommit => ({
      sha: shas[index]!, shortSha: shas[index]!.slice(0, 7), parents: shas.slice(index + 1, index + 2), author: "Demo Developer", authorEmail: DEMO_AUTHOR_EMAIL,
      timestamp: Math.round(nowMs / 1000) - DAY * (index * 2 + 1) - order * 3_000, subject, head: index === 0,
      refs: index ? [] : [{ name: "main", kind: "local" }, { name: "origin/main", kind: "remote" }, { name: project.worktree, kind: "local" }],
    }));
    for (const worktree of worktrees!) {
      const headFiles = workingFiles(files, worktree.path), paths = Object.keys(headFiles);
      const share = Math.ceil(paths.length / shas.length);
      const upTo = (commit: number): GitFiles => Object.fromEntries(paths.slice(0, share * (shas.length - commit)).map((path) => [path, headFiles[path]!]));
      const revisions = Object.fromEntries(shas.map((id, index): [string, GitRevision] => [id, { before: upTo(index + 1), after: upTo(index), message: project.commits[index]! }]));
      state.repositories[worktree.path] = {
        projectId: project.id, root: worktree.path, branch: worktree.branch, head: shas[0]!, headFiles, index: structuredClone(headFiles), history, revisions,
        branches: ["main", project.worktree], upstream: `origin/${worktree.branch}`, ahead: 0, behind: 0, gh: true, pr: null,
      };
    }
  }
  return state;
}

export function furnish(slices: MockSlices, projects: readonly StoryProject[], nowMs: number): void {
  const files = folders(projects), [environment] = Object.keys(slices.files.environments);
  slices.files.environments[environment!] = files;
  slices.git = repositories(projects, files, nowMs);
  slices.models = structuredClone(SHOWCASE_MODELS);
  for (const [provider, { version }] of Object.entries(latest)) {
    const binary = slices.providers.binaries[provider];
    if (binary?.version) binary.version = binary.version.replace(/\d+(\.\d+)+/, version);
  }
  slices.sessions.clear(); slices.sessionHistory.clear(); slices.pins.clear(); slices.checkpoints.clear(); slices.documents.clear();
  slices.automations.rows.clear(); slices.automations.runs = []; slices.automations.reminders.clear();
  slices.notifications.rows.clear(); slices.terminals.clear();
  slices.folders.folders = []; slices.folders.revisions.clear();
  slices.notes.notes = []; slices.machines.rows = []; slices.mcp.servers = []; slices.plugins.plugins = [];
}
