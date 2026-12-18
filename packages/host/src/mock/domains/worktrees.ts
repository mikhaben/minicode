import type { RemovalCheck, Worktree, WorktreeRemoval, WorktreeReservation, WorktreeRemovalReview, WorktreesRemoveParams } from "@minicode/protocol";
import { workingFiles, type GitRepository } from "../gitWorld";
import type { MockContext, MockDomain } from "../state";
import { worktreeFixtures } from "../worktreeFixtures";
import { publishSession } from "./sessions";

interface Worktrees { trees: Map<string, Worktree & { projectId: string }>; reservations: WorktreeReservation[]; revision: number }
declare module "../state" { interface MockSlices { worktrees: Worktrees } }
/** BE worktrees.rs: outside a repository the listing fails `internal` with Git's own message and no reason. */
const NOT_A_REPOSITORY = "fatal: not a git repository (or any of the parent directories): .git";
const inside = (path: string, root: string) => path === root || path.startsWith(`${root}/`);
function project(ctx: MockContext, projectId: string) {
  const value = ctx.slice("projects").find(item => item.id === projectId);
  if (!value) ctx.fail("not_found", "project_not_found", `Unknown project ${projectId}`);
  return value;
}
function summary(ctx: MockContext, tree: Worktree): Worktree {
  const repo = ctx.slice("git").repositories[tree.path];
  const { projectId: _projectId, ...value } = tree as Worktree & { projectId?: string };
  const missing = ctx.slice("files").environments[ctx.env ?? "local"][tree.path]?.kind !== "directory";
  const working = workingFiles(ctx.slice("files").environments[ctx.env ?? "local"], tree.path);
  return { ...value, head: repo?.head ?? value.head, branch: repo ? repo.branch : value.branch, missing, removalIdentity: missing ? undefined : value.removalIdentity, dirty: repo ? JSON.stringify(working) !== JSON.stringify(repo.headFiles) : null, unpushed: repo?.ahead ?? null, sessionIds: [...ctx.slice("sessions").values()].filter(session => inside(session.session.worktreeCwd ?? session.session.cwd, tree.path) && !session.session.worktreeRemoved).map(session => session.session.id) };
}
function roots(ctx: MockContext, id: string) {
  const owner = project(ctx, id);
  // BE worktrees.rs: project path is byte-escaped, '/' -> '-', other bytes -> '~HH'.
  const token = [...new TextEncoder().encode(owner.cwd)].map(byte => byte === 47 ? "-" : /[A-Za-z0-9_.]/.test(String.fromCharCode(byte)) ? String.fromCharCode(byte) : `~${byte.toString(16).toUpperCase().padStart(2, "0")}`).join("");
  return { projectPath: owner.cwd, defaultRoot: `${ctx.world.home}/.minicode/worktrees/${token}` };
}
function reserveChanged(ctx: MockContext) {
  const state = ctx.slice("worktrees");
  ctx.publish("worktrees.reservations", () => true, { kind: "event", data: structuredClone(state.reservations), cursor: String(++state.revision) });
}
function refusal(reason: NonNullable<RemovalCheck["reason"]>, detail: string): RemovalCheck { return { removed: false, reason, detail }; }
function check(ctx: MockContext, params: WorktreesRemoveParams, removal: boolean, missingAccepted = false): RemovalCheck {
  project(ctx, params.projectId);
  const state = ctx.slice("worktrees"), tree = state.trees.get(params.path);
  if (!tree || tree.projectId !== params.projectId) return refusal("not_worktree", "Path is not a registered worktree");
  if (tree.isMain) return refusal("main_checkout", "The main checkout cannot be removed");
  if (params.path === "/" || params.path === ctx.world.home || [...state.trees.values()].some(other => other.path !== tree.path && inside(other.path, tree.path))) return refusal("contains_worktree", "The folder contains another worktree");
  if (tree.locked) return refusal("locked", "The worktree is locked");
  const value = summary(ctx, tree);
  if (!value.branch) return refusal("detached", "The worktree has a detached HEAD");
  if (removal && state.reservations.some(entry => inside(tree.path, entry.path))) return refusal("busy", "A removal holds the worktree");
  if (removal && value.missing && !params.force && !missingAccepted) return refusal("missing", "The worktree folder is missing");
  if ([...ctx.slice("terminals").values()].some(terminal => terminal.summary.running && inside(terminal.summary.cwd, tree.path))) return refusal("terminals", "Terminals are running in the worktree");
  if (removal && [...ctx.slice("git").runningCwds].some(cwd => inside(cwd, tree.path))) return refusal("live_provider", "A session harness is running in the worktree");
  if (removal && value.sessionIds.length && !params.keepSessions) return refusal("sessions", `Sessions use this worktree: ${value.sessionIds.join(", ")}`);
  if (!value.missing && value.dirty && !params.force) return refusal("dirty", "The worktree has uncommitted changes");
  return { removed: true };
}
function branch(ctx: MockContext, input: string) {
  const name = input.trim();
  if (!name || /^[-@]/.test(name) || /[\s~^:?*\[\\\0]/.test(name) || name.includes("..") || name.includes("@{") || name.endsWith(".") || name.split("/").some(part => !part || part.startsWith(".") || part.endsWith(".lock"))) ctx.fail("bad_request", "branch_name_invalid", `Invalid branch ${input}`);
  return name;
}
function mkdir(ctx: MockContext, path: string) {
  const files = ctx.slice("files").environments[ctx.env ?? "local"];
  if (files[path]) return;
  const parent = path.slice(0, path.lastIndexOf("/")) || "/";
  if (path !== "/") mkdir(ctx, parent);
  files[path] = { kind: "directory", mtimeMs: ctx.scheduler.now(), entry: { name: path.split("/").pop() || "/", path, isDir: true, ignored: false } };
}
export const worktreesDomain = {
  createSlice: (scenario, _workspace, world) => ({ worktrees: { trees: new Map(worktreeFixtures(scenario, world).map(tree => [tree.path, { ...tree, removalIdentity: tree.isMain ? undefined : `fixture:${tree.path}` }])), reservations: [], revision: 0 } }),
  methods: {
    "worktrees.cleanup": (ctx, params) => {
      if (params.apply) ctx.fail("bad_request", "mock_cleanup_unsupported", "Automatic cleanup requires an isolated real Git repository");
      return { entries: [...ctx.slice("worktrees").trees.values()].filter(tree => !tree.isMain && (!params.projectId || tree.projectId === params.projectId)).map(tree => ({
        at: ctx.scheduler.now(), path: tree.path, branch: tree.branch,
        outcome: "kept", reason: "Cleanup inspection requires an isolated real Git repository", trigger: "manual",
      })) };
    },
    "worktrees.project": (ctx, { cwd }) => {
      if (!cwd.startsWith("/") || cwd.includes("\0")) ctx.fail("bad_request", "path_not_absolute", `Path must be absolute: ${cwd}`);
      const repo = Object.values(ctx.slice("git").repositories).filter(item => inside(cwd, item.root)).sort((a, b) => b.root.length - a.root.length)[0];
      if (!repo) ctx.fail("internal", undefined, NOT_A_REPOSITORY);
      return { projectId: repo.projectId };
    },
    "worktrees.list": (ctx, { projectId }) => {
      const location = roots(ctx, projectId);
      if (!ctx.slice("git").repositories[location.projectPath]) ctx.fail("internal", undefined, NOT_A_REPOSITORY);
      return { ...location, worktrees: [...ctx.slice("worktrees").trees.values()].filter(tree => tree.projectId === projectId).sort((a, b) => Number(b.isMain) - Number(a.isMain)).map(tree => summary(ctx, tree)) };
    },
    "worktrees.create": (ctx, params) => {
      const location = roots(ctx, params.projectId), name = branch(ctx, params.branch), state = ctx.slice("worktrees"), repositories = ctx.slice("git").repositories;
      const source = repositories[params.cwd ?? location.projectPath];
      if (!source || source.projectId !== params.projectId) ctx.fail("bad_request", "worktree_base_invalid", "Unknown source checkout");
      if ([...state.trees.values()].some(tree => tree.projectId === params.projectId && summary(ctx, tree).branch === name)) ctx.fail("conflict", "branch_has_worktree", `Branch ${name} already has a worktree`);
      if (params.existing ? !source.branches.includes(name) : source.branches.includes(name)) ctx.fail(params.existing ? "bad_request" : "conflict", params.existing ? "worktree_base_invalid" : "branch_name_invalid", `Branch ${name} is ${params.existing ? "unknown" : "already present"}`);
      const base = params.existing ? name : params.base || "HEAD";
      if (base !== "HEAD" && !source.branches.includes(base) && !source.history.some(commit => commit.sha === base)) ctx.fail("bad_request", "worktree_base_invalid", `Unknown base ${base}`);
      const baseRepo = Object.values(repositories).find(repo => repo.projectId === params.projectId && repo.branch === base);
      const head = base === "HEAD" ? source.head : baseRepo?.head ?? source.history.find(commit => commit.sha === base || commit.refs.some(ref => ref.kind === "local" && ref.name === base))?.sha ?? source.head;
      const headFiles = structuredClone(baseRepo?.headFiles ?? source.revisions[head]?.after ?? source.headFiles);
      const path = `${location.defaultRoot}/${name.replace(/[^A-Za-z0-9_-]/g, "-")}`;
      if (ctx.slice("files").environments[ctx.env ?? "local"][path]) ctx.fail("conflict", "worktree_path_exists", `Path already exists: ${path}`);
      mkdir(ctx, path);
      for (const [relative, version] of Object.entries(headFiles)) {
        const target = `${path}/${relative}`; mkdir(ctx, target.slice(0, target.lastIndexOf("/")));
        ctx.slice("files").environments[ctx.env ?? "local"][target] = { ...structuredClone(version), mtimeMs: ctx.scheduler.now(), entry: { name: relative.split("/").pop()!, path: target, isDir: false, ignored: false } };
      }
      if (!source.branches.includes(name)) for (const repo of Object.values(repositories).filter(repo => repo.projectId === params.projectId)) repo.branches.push(name);
      const repo: GitRepository = { ...structuredClone(source), root: path, branch: name, head, headFiles, index: structuredClone(headFiles), upstream: null, ahead: 0, behind: 0, pr: null };
      repositories[path] = repo;
      const tree = { projectId: params.projectId, path, removalIdentity: crypto.randomUUID(), branch: name, head: repo.head, isMain: false, locked: false, prunable: false, missing: false, dirty: false, unpushed: 0, sessionIds: [], createdAt: ctx.scheduler.now() };
      state.trees.set(path, tree);
      return { ...summary(ctx, tree), ...location };
    },
    "worktrees.checkRemove": (ctx, params) => check(ctx, params, false),
    "worktrees.remove": (ctx, params) => remove(ctx, params),
    "worktrees.removeReviewed": (ctx, { review, ...params }) =>
      remove(ctx, { ...params, keepSessions: true }, review),
  }, topics: { "worktrees.reservations": (ctx, _params, sink) => { const state = ctx.slice("worktrees"); sink.snapshot(structuredClone(state.reservations), String(state.revision)); return { close() {} }; } },
} satisfies MockDomain;
function checkReview(ctx: MockContext, path: string, review: WorktreeRemovalReview | undefined): RemovalCheck | undefined {
  if (!review) return;
  const tree = ctx.slice("worktrees").trees.get(path);
  if (!tree) return refusal("not_worktree", "Path is not a registered worktree");
  const current = summary(ctx, tree);
  if (current.branch !== review.branch || current.head !== review.head) {
    return refusal("git_refused", "The worktree branch or commit changed. Refresh and review it again.");
  }
  if (review.kind === "missing") {
    if (!current.missing) return refusal("git_refused", "The working folder is present. Refresh and review it again.");
  } else if (current.missing || current.removalIdentity !== review.identity || current.unpushed !== 0) {
    return refusal("git_refused", "The worktree changed or could not be verified. Refresh and review it again.");
  }
}
async function remove(ctx: MockContext, params: WorktreesRemoveParams, review?: WorktreeRemovalReview): Promise<RemovalCheck | WorktreeRemoval> {
  const initial = checkReview(ctx, params.path, review) ?? check(ctx, params, true, review?.kind === "missing"); if (!initial.removed) return initial;
  const state = ctx.slice("worktrees"), reservationId = crypto.randomUUID();
  state.reservations.push({ reservationId, path: params.path }); reserveChanged(ctx);
  try {
    let result;
    try { result = await ctx.requestClient("editorPreflight", { paths: [params.path] }); }
    catch { return refusal("preflight_timeout", "Editor preflight failed or exceeded client_request_ms=5000"); }
    if (result.blockers.length) return refusal("open_editors", result.blockers.map(blocker => `${blocker.kind}: ${blocker.path}`).join("\n"));
    state.reservations = state.reservations.filter(entry => entry.reservationId !== reservationId);
    const final = checkReview(ctx, params.path, review) ?? check(ctx, params, true, review?.kind === "missing"); if (!final.removed) return final;
    const sessionIds = summary(ctx, state.trees.get(params.path)!).sessionIds, projectCwd = project(ctx, params.projectId).cwd;
    for (const id of sessionIds) {
      const session = structuredClone(ctx.slice("sessions").get(id)!);
      session.session.cwd = projectCwd; session.session.worktreeCwd = undefined; session.session.workspaceMode = undefined; session.session.worktreeBase = undefined; session.session.worktreeRemoved = true; session.session.branch = undefined; session.session.providerSessionId = undefined; session.autoWorktreeBranch = undefined; session.checkpoint = { files: [] }; session.revision++;
      ctx.slice("checkpoints").delete(id);
      publishSession(ctx, session);
    }
    const files = ctx.slice("files").environments[ctx.env ?? "local"];
    for (const path of Object.keys(files)) if (inside(path, params.path)) delete files[path];
    delete ctx.slice("git").repositories[params.path]; state.trees.delete(params.path);
    return { removed: true, sessionIds, projectCwd };
  } finally { state.reservations = state.reservations.filter(entry => entry.reservationId !== reservationId); reserveChanged(ctx); }
}
