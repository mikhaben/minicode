import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { TextRunView } from "@minicode/protocol";
import { configureHost, host } from "../runtime";
import { createMockHost } from "./host";
import { createManualScheduler } from "./scheduler";
import { createWireValidator } from "./validate.testHelpers";
import { gitDomain } from "./domains/git";
import type { GitState } from "./gitWorld";
import { WORLD } from "./world";

const root = WORLD.demo[0].cwd;
const worktree = WORLD.demo[0].worktrees!.find((tree) => !tree.isMain)!.path;
let state: GitState;
let scheduler: ReturnType<typeof createManualScheduler>;
const validate = createWireValidator();
it("creates a branch without discarding the dirty demo tree", async () => {
  const source = createMockHost({ scenario: "demo", scheduler: createManualScheduler(), validate });
  const before = await source.call("files.readText", { path: `${root}/src/main.ts` });
  expect(await source.call("git.createBranch", { cwd: root, name: "review-fix" })).toEqual({ branch: "review-fix" });
  expect(await source.call("files.readText", { path: `${root}/src/main.ts` })).toEqual(before);
  expect(await source.call("git.checkout", { cwd: root, name: "review-fix" })).toEqual({ branch: "review-fix" });
  expect(await source.call("files.readText", { path: `${root}/src/main.ts` })).toEqual(before);
});

function setup(scenario: "demo" | "empty" | "stress" = "demo") {
  state = gitDomain.createSlice(scenario).git!;
  const creation = vi
    .spyOn(gitDomain, "createSlice")
    .mockReturnValue({ git: state });
  scheduler = createManualScheduler();
  const source = createMockHost({ scenario, scheduler, validate });
  creation.mockRestore();
  const call = source.call.bind(source);

  configureHost({
    ...source,
    async call(method, params, options) {
      const result = await call(method, params, options);
      expect(validate(`#/methods/${method}/result`, result), method).toBeNull();
      return result;
    },
  });
}
beforeEach(() => setup());
afterEach(() => vi.restoreAllMocks());

it("stages a working file, commits only the index, and exposes the new history and diff sections", async () => {
  const initial = await host.call("git.diffIndex", { cwd: root });
  expect(initial.files).toEqual(
    expect.arrayContaining([
      expect.objectContaining({
        relative: "README.md",
        status: "modified",
        staged: true,
        unstaged: false,
      }),
      expect.objectContaining({
        relative: "package.json",
        status: "added",
        staged: true,
      }),
      expect.objectContaining({
        relative: "src/obsolete.ts",
        status: "deleted",
        staged: true,
      }),
      expect.objectContaining({
        relative: "src/main.ts",
        status: "modified",
        staged: false,
        unstaged: true,
      }),
      expect.objectContaining({
        relative: "assets/archive.bin",
        status: "untracked",
        unstaged: true,
      }),
      expect.objectContaining({
        relative: "src/removed.ts",
        status: "deleted",
        staged: false,
        unstaged: true,
      }),
    ]),
  );
  const working = await host.call("files.readText", { path: `${root}/src/main.ts` }).then(result => result.content);
  expect((await host.call("git.fileDiff", { cwd: root, relative: "src/main.ts", staged: false })).current).toBe(working);
  await host.call("git.stageFile", { cwd: root, relative: "src/main.ts" });
  expect(
    (await host.call("git.diffIndex", { cwd: root })).files.find(
      (file) => file.relative === "src/main.ts",
    ),
  ).toMatchObject({ staged: true, unstaged: false });
  expect((await host.call("git.fileDiff", { cwd: root, relative: "src/main.ts", staged: "staged" === "staged" })).original).toContain(
    "Hello, Minicode!",
  );
  await host.call("git.commit", { cwd: root, message: "Update the workspace\n\nKeep files coherent.", amend: false });
  const after = await host.call("git.diffIndex", { cwd: root });
  expect(after.stagedTotal).toBe(0);
  expect(after.files.every((file) => !file.staged)).toBe(true);
  expect(after.files.some((file) => file.relative === "src/main.ts")).toBe(
    false,
  );
  expect(after.unstagedTotal).toBeGreaterThan(0);
  const history = await host.call("git.history", { cwd: root, limit: 200 });
  expect(history.commits[0]).toMatchObject({
    head: true,
    subject: "Update the workspace",
    parents: [initial.head],
  });
  expect(history.commits[0].shortSha).not.toBe("0000000");
  expect(await host.call("git.headMessage", { cwd: root }).then(result => result.message)).toBe(
    "Update the workspace\n\nKeep files coherent.",
  );
  expect(
    (await host.call("git.commitFiles", { cwd: root, sha: history.head! }).then(result => result.files)).map((file) => file.relative),
  ).toEqual(["README.md", "package.json", "src/main.ts", "src/obsolete.ts"]);
  expect(
    (await host.call("git.commitFileDiff", { cwd: worktree, sha: history.head!, relative: "src/main.ts" })).current,
  ).toBe(working);
  await host.call("git.push", { cwd: root });
  await host.call("git.pull", { cwd: root });
  await host.call("git.sync", { cwd: root });
  expect((await host.call("git.diffIndex", { cwd: root })).ahead).toBe(0);
});

it("keeps partial staging separate from editor contents and restores discarded files from the index", async () => {
  const path = `${root}/src/main.ts`,
    working = await host.call("files.readText", { path: path }).then(result => result.content);
  await host.call("git.stageContents", { cwd: root, relative: "src/main.ts", contents: "partially staged\n" });
  expect(await host.call("files.readText", { path: path }).then(result => result.content)).toBe(working);
  expect(
    (await host.call("git.diffIndex", { cwd: root })).files.find(
      (file) => file.relative === "src/main.ts",
    ),
  ).toMatchObject({ staged: true, unstaged: true });
  expect(await host.call("git.fileDiff", { cwd: root, relative: "src/main.ts", staged: false })).toMatchObject({
    original: "partially staged\n",
    current: working,
  });
  await host.call("git.discardFile", { cwd: root, relative: "src/main.ts" });
  expect(await host.call("files.readText", { path: path }).then(result => result.content)).toBe("partially staged\n");
  await host.call("git.unstageFile", { cwd: root, relative: "src/main.ts" });
  expect(
    (await host.call("git.diffIndex", { cwd: root })).files.find(
      (file) => file.relative === "src/main.ts",
    ),
  ).toMatchObject({ staged: false, unstaged: true });
  await host.call("git.unstageAll", { cwd: root });
  await host.call("git.discardAll", { cwd: root });
  expect((await host.call("git.diffIndex", { cwd: root })).files).toEqual([]);
  await host.call("files.writeText", { path: path, content: "saved by editor\n" });
  expect((await host.call("git.fileDiff", { cwd: root, relative: "src/main.ts", staged: false })).current).toBe(
    "saved by editor\n",
  );
  await host.call("git.stageAll", { cwd: root });
  await host.call("git.commit", { cwd: root, message: "Editor save", amend: false });
  expect((await host.call("git.diffStats", { cwd: root })).files).toBe(0);
  await host.call("git.commit", { cwd: root, message: "Edited message", amend: true });
  expect(await host.call("git.headMessage", { cwd: root }).then(result => result.message)).toBe("Edited message");
  expect(await host.call("git.commitFiles", { cwd: root, sha: (await host.call("git.history", { cwd: root, limit: 200 })).head! }).then(result => result.files)).toEqual(
    expect.arrayContaining([
      expect.objectContaining({ relative: "src/main.ts", status: "modified" }),
    ]),
  );
});

// Defects: a turn in one worktree blocks another checkout's switch, a turn in the same checkout
// does not, or the refusal stops naming who holds the checkout.
it("holds a branch switch only for turns in that checkout, then supports clean branch operations", async () => {
  await host.call("git.stash", { cwd: root });
  state.runningCwds.add(worktree);
  await expect(host.call("git.checkout", { cwd: worktree, name: "main" })).rejects.toMatchObject({
    wire: {
      code: "busy",
      reason: "sessions_running",
      message: "A session is running a turn in this checkout; stop it or wait for it first",
    },
  });
  state.runningCwds.add(root);
  await expect(host.call("git.checkout", { cwd: root, name: "ui/sidebar-polish" })).rejects.toMatchObject({
    wire: { code: "busy", reason: "sessions_running" },
  });
  state.runningCwds.delete(root);
  expect(await host.call("git.branches", { cwd: root })).toMatchObject({
    branches: expect.arrayContaining([{ name: "ui/sidebar-polish", current: false, worktree }]),
  });
  expect(await host.call("git.checkout", { cwd: root, name: "ui/sidebar-polish" }).then(result => result.branch)).toBe(
    "ui/sidebar-polish",
  );
  state.runningCwds.clear();
  expect(await host.call("git.createBranch", { cwd: root, name: "ui/new-review" }).then(result => result.branch)).toBe("ui/new-review");
  expect(await host.call("git.branches", { cwd: root })).toMatchObject({
    current: "ui/new-review",
    branches: expect.arrayContaining([
      { name: "ui/new-review", current: true },
    ]),
  });
  await expect(host.call("git.pull", { cwd: root })).rejects.toMatchObject({
    wire: { reason: "no_upstream" },
  });
  await host.call("git.push", { cwd: root });
  expect((await host.call("git.diffIndex", { cwd: root })).upstream).toBe("origin/ui/new-review");
});

it("serves binary and over-limit diffs, merge history, worktree branches and pull requests", async () => {
  expect(await host.call("git.fileDiff", { cwd: root, relative: "assets/logo.png", staged: false })).toMatchObject({
    binary: true,
    original: "",
    current: "",
  });
  expect(
    await host.call("git.fileDiff", { cwd: root, relative: "assets/over-preview-limit.bin", staged: false }),
  ).toMatchObject({ tooLarge: true });
  expect(await host.call("git.fileDiff", { cwd: root, relative: "assets/archive.bin", staged: false })).toMatchObject({
    status: "untracked",
  });
  expect((await host.call("git.history", { cwd: root, limit: 200 })).commits[0].parents).toHaveLength(2);
  expect((await host.call("git.branches", { cwd: worktree })).current).toBe("ui/sidebar-polish");
  expect(await host.call("git.prStatus", { cwd: worktree }).then(result => result.pr)).toMatchObject({ number: 42 });
  const context = await host.call("git.rangeContext", { cwd: worktree });
  expect(
    await host.call("git.prCreate", { cwd: worktree, title: "Workspace PR", body: "Details", base: context.base, head: context.head }).then(result => result.url),
  ).toContain("/pull/");
  expect(await host.call("git.prStatus", { cwd: worktree }).then(result => result.pr)).toMatchObject({ title: "Workspace PR" });

  state.repositories[root].revisions["b".repeat(40)].after["README.md"] = { kind: "text", content: "Target branch documentation\n" };
  await expect(host.call("git.checkout", { cwd: root, name: "ui/sidebar-polish" }).then(result => result.branch)).rejects.toMatchObject({
    wire: { reason: "local_changes" },
  });
  await expect(host.call("git.stageFile", { cwd: root, relative: "../outside.ts" })).rejects.toMatchObject({
    wire: { reason: "path_invalid" },
  });
});

it("uses paths from cwd for nested source actions and counts only edited lines in separated hunks", async () => {
  const source = `${root}/src`,
    path = `${source}/main.ts`;
  await host.call("git.stageContents", { cwd: source, relative: "main.ts", contents: "nested staging\n" });
  expect(await host.call("git.fileDiff", { cwd: source, relative: "main.ts", staged: "staged" === "staged" })).toMatchObject({
    relative: "main.ts",
    path,
    current: "nested staging\n",
  });
  expect(
    (await host.call("git.diffIndex", { cwd: source })).files.map((file) => file.relative),
  ).toContain("main.ts");
  expect(
    (await host.call("git.diffIndex", { cwd: source })).files.some((file) =>
      file.relative.startsWith("src/"),
    ),
  ).toBe(false);
  await host.call("git.unstageAll", { cwd: root });
  await host.call("git.discardAll", { cwd: root });
  await host.call("files.writeText", { path: path, content: "old first\ncontext\nold last\n" });
  await host.call("git.stageAll", { cwd: source });
  await host.call("git.commit", { cwd: root, message: "Baseline for two hunks", amend: false });
  await host.call("files.writeText", { path: path, content: "new first\ncontext\nnew last\n" });
  expect(await host.call("git.diffStats", { cwd: root })).toEqual({
    files: 1,
    additions: 2,
    deletions: 2,
  });
});

it("counts every line of a large added or emptied file without walking each edit distance", async () => {
  const lines = 20_000,
    path = `${root}/src/large.ts`;
  await host.call("files.writeText", { path: path, content: "const value = 1;\n".repeat(lines) });
  expect((await host.call("git.diffIndex", { cwd: root })).files.find((file) => file.path === path)).toMatchObject({
    status: "untracked",
    additions: lines,
    deletions: 0,
  });
  await host.call("git.stageAll", { cwd: root });
  await host.call("git.commit", { cwd: root, message: "Large file", amend: false });
  await host.call("files.writeText", { path: path, content: "" });
  expect((await host.call("git.diffIndex", { cwd: root })).files.find((file) => file.path === path)).toMatchObject({
    additions: 0,
    deletions: lines,
  });
  expect(await host.call("git.diffStats", { cwd: root })).toMatchObject({ files: 1, additions: 0, deletions: lines });
});

it("keeps non-Git and empty projects empty, and surfaces the stress refusals and uncapped totals", async () => {
  const notes = WORLD.demo.find((project) => !project.worktrees)!.cwd;
  expect((await host.call("git.diffIndex", { cwd: notes })).files).toEqual([]);
  expect((await host.call("git.history", { cwd: notes, limit: 200 })).commits).toEqual([]);
  expect((await host.call("git.branches", { cwd: notes })).branches).toEqual([]);
  await expect(host.call("git.stageAll", { cwd: notes })).rejects.toMatchObject({
    wire: { reason: "not_a_repository" },
  });
  setup("empty");
  expect((await host.call("git.diffIndex", { cwd: "/Users/demo" })).files).toEqual([]);
  setup("stress");
  const listing = await host.call("git.diffIndex", { cwd: root });
  expect(listing.truncated).toBe(true);
  expect(listing.unstagedTotal).toBeGreaterThan(1000);
  expect(listing.files.filter((file) => file.unstaged)).toHaveLength(1000);
  await expect(host.call("git.pull", { cwd: root })).rejects.toMatchObject({
    wire: { reason: "no_upstream" },
  });
  await expect(host.call("git.push", { cwd: root })).rejects.toMatchObject({
    wire: { reason: "no_upstream" },
  });
  await expect(host.call("git.sync", { cwd: root })).rejects.toMatchObject({
    wire: { reason: "no_upstream" },
  });
  await expect(
    host.call("git.push", { cwd: WORLD.stress.find((project) => project.id === "project-atlas")!.cwd }),
  ).rejects.toMatchObject({ wire: { reason: "detached_head" } });
  await expect(
    host.call("git.prCreate", { cwd: root, title: "PR", body: "Body", base: "main", head: "main" }).then(result => result.url),
  ).rejects.toMatchObject({
    wire: { code: "unavailable", reason: "gh_not_installed" },
  });
});

it("publishes cumulative commit and PR text runs through done", async () => {
  for (const [purpose, cwd] of [["commit", root], ["pr", worktree]] as const) {
    const { runId } = await host.call("text.run", { cwd, purpose, harness: "claude", prompt: "Synthetic request" });
    const views: TextRunView[] = [];
    const subscription = host.subscribe("text.run", { runId }, { snapshot: view => views.push(view), event: view => views.push(view) });
    scheduler.advance(0);
    scheduler.advance(120);
    expect(views.at(-1)).toMatchObject({ status: "running", purpose });
    expect(views.at(-1)!.text.length).toBeGreaterThan(0);
    scheduler.advance(120);
    expect(views.at(-1)).toMatchObject({ status: "done", purpose });
    if (purpose === "commit") expect(JSON.parse(views.at(-1)!.text)).toEqual({ subject: "Polish the workspace", body: "Keep file navigation clear." });
    else expect(JSON.parse(views.at(-1)!.text)).toMatchObject({ title: "Polish the workspace", body: "## Summary\n- Keep file navigation clear.\n\n## Testing\n- Mock checks passed." });
    subscription.close();
  }
});

it("uses command IDs for text runs, queues per harness, and cancellation advances the next run", async () => {
  const params = {
    harness: "claude",
    cwd: root,
    purpose: "title",
    prompt: "Name it",
  };
  await expect(
    host.call("text.run", { ...params, cwd: "~" }),
  ).rejects.toMatchObject({ wire: { reason: "path_not_absolute" } });
  expect(await host.call("text.run", params, { commandId: "first" })).toEqual({
    runId: "first",
  });
  expect(await host.call("text.run", params, { commandId: "first" })).toEqual({
    runId: "first",
  });
  await host.call("text.run", params, { commandId: "second" });
  scheduler.advance(0);
  const views: TextRunView[] = [];
  const subscription = host.subscribe(
    "text.run",
    { runId: "second" },
    { snapshot: (view) => views.push(view), event: (view) => views.push(view) },
  );
  scheduler.advance(0);
  expect(views[0].status).toBe("queued");
  expect(await host.call("text.cancel", { runId: "first" })).toEqual({
    cancelled: true,
  });
  scheduler.advance(0);
  expect(views.at(-1)!.status).toBe("running");
  scheduler.advance(240);
  expect(views.at(-1)).toMatchObject({
    status: "done",
    text: "Workspace update",
  });
  expect(await host.call("text.cancel", { runId: "second" })).toEqual({
    cancelled: false,
    reason: "already_finished",
  });
  subscription.close();
  await host.call("text.run", params, { commandId: "cancelled" });
  expect(await host.call("text.cancel", { runId: "cancelled" })).toMatchObject({ cancelled: true });
  expect(await host.call("text.cancel", { runId: "cancelled" })).toMatchObject({ cancelled: false });
});

it("gives every demo commit its author's email, two authors in all", async () => {
  const { commits } = await host.call("git.history", { cwd: root, limit: 200 });
  expect(commits.every((commit) => commit.authorEmail)).toBe(true);
  expect([...new Set(commits.map((commit) => commit.authorEmail))].sort()).toEqual(["demo@example.com", "riley@example.com"]);
});

it("resolves exactly the demo author's account with an inline image, case-insensitively", async () => {
  const { authors } = await host.call("git.commitAuthors", {
    cwd: root,
    emails: ["Riley@Example.com", "DEMO@example.com", "demo@example.com"],
  });
  expect(authors).toEqual([{ email: "demo@example.com", login: "demo-developer", avatarUrl: expect.stringMatching(/^data:image\/png;base64,/) }]);
  await expect(
    host.call("git.commitAuthors", { cwd: root, emails: Array.from({ length: 501 }, (_, index) => `a${index}@example.com`) }),
  ).rejects.toMatchObject({ wire: { code: "limit_exceeded" } });
});

it("pages the history from the first page's tip, so a commit between pages neither shifts nor repeats a page", async () => {
  const whole = await host.call("git.history", { cwd: root, limit: 200 });
  expect(whole.next).toBeUndefined();
  const first = await host.call("git.history", { cwd: root, limit: 2 });
  expect(first.commits.map((commit) => commit.sha)).toEqual(whole.commits.slice(0, 2).map((commit) => commit.sha));
  expect(first.next).toEqual({ tips: [whole.head], skip: 2 });
  await host.call("git.stageFile", { cwd: root, relative: "src/main.ts" });
  await host.call("git.commit", { cwd: root, message: "Landed between pages", amend: false });
  const second = await host.call("git.history", { cwd: root, limit: 2, after: first.next });
  expect(second.commits.map((commit) => commit.sha)).toEqual(whole.commits.slice(2, 4).map((commit) => commit.sha));
  expect(second.next).toBeUndefined();
  await expect(host.call("git.history", { cwd: root, limit: 2, after: { tips: ["HEAD"], skip: 2 } })).rejects.toMatchObject({
    wire: { code: "bad_request", reason: "commit_invalid" },
  });
  await expect(host.call("git.history", { cwd: root, limit: 2, after: { tips: ["0".repeat(40)], skip: 2 } })).rejects.toMatchObject({
    wire: { code: "not_found", reason: "commit_not_found" },
  });
});

it("lists a worktree's whole history on its first page and pages from the first commit listed", async () => {
  const whole = await host.call("git.history", { cwd: worktree, limit: 200 });
  expect(whole.head).not.toBe(whole.commits[0].sha);
  expect(whole.commits.map((commit) => commit.sha)).toEqual(
    (await host.call("git.history", { cwd: root, limit: 200 })).commits.map((commit) => commit.sha),
  );
  const first = await host.call("git.history", { cwd: worktree, limit: 2 });
  expect(first.commits.map((commit) => commit.sha)).toEqual(whole.commits.slice(0, 2).map((commit) => commit.sha));
  expect(first.next).toEqual({ tips: [whole.commits[0].sha], skip: 2 });
  const second = await host.call("git.history", { cwd: worktree, limit: 2, after: first.next });
  expect(second.commits.map((commit) => commit.sha)).toEqual(whole.commits.slice(2, 4).map((commit) => commit.sha));
});

it("answers a commit's body and committer, cuts a long body and refuses what is not a commit", async () => {
  const { commits } = await host.call("git.history", { cwd: root, limit: 200 });
  const documented = commits.find((commit) => commit.subject === "Document the workflow")!;
  expect(documented.refs.map((ref) => ref.kind)).toEqual(["local", "tag", "remote"]);
  const details = await host.call("git.commitDetails", { cwd: root, sha: documented.sha.slice(0, 7) });
  expect(details.body).toBe("Explain how a change moves from a branch to main:\nreview first, then merge.\n\nCo-authored-by: Demo Developer <demo@example.com>");
  expect(details.truncated).toBe(false);
  expect(details.committer.name).not.toBe(documented.author);
  const titled = await host.call("git.commitDetails", { cwd: root, sha: commits[0].sha });
  expect(titled).toMatchObject({ body: "", committer: { name: commits[0].author, email: commits[0].authorEmail } });
  await host.call("files.writeText", { path: `${root}/src/main.ts`, content: "long body\n" });
  await host.call("git.stageFile", { cwd: root, relative: "src/main.ts" });
  await host.call("git.commit", { cwd: root, message: `Long\n\n${"é".repeat(19000)}`, amend: false });
  const long = await host.call("git.commitDetails", { cwd: root, sha: (await host.call("git.history", { cwd: root, limit: 1 })).head! });
  expect(long.truncated).toBe(true);
  expect(long.body).toBe("é".repeat(9500));
  await expect(host.call("git.commitDetails", { cwd: root, sha: "HEAD" })).rejects.toMatchObject({
    wire: { code: "bad_request", reason: "commit_invalid" },
  });
  await expect(host.call("git.commitDetails", { cwd: root, sha: "0".repeat(40) })).rejects.toMatchObject({
    wire: { code: "not_found", reason: "commit_not_found" },
  });
});
