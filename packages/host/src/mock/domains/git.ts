import type { GitChangedFile, GitFileStatus } from "@minicode/protocol";
import {
  workingFiles,
  type GitFiles,
  type GitRepository,
  type GitState,
  type GitVersion,
} from "../gitWorld";
import type { MockContext, MockDomain } from "../state";
import { checkLimit } from "../../errors";
import { localWorld } from "../worldDescriptor";
import { fileWorld } from "../fileWorld";
import { DEMO_AUTHOR_EMAIL, DEMO_AUTHORS, gitWorld } from "../gitWorld";
import { writeFile } from "./files";

declare module "../state" {
  interface MockSlices {
    git: GitState;
  }
}
const COMMIT_BODY_BYTES = 19000;
const equal = (a?: GitVersion, b?: GitVersion) =>
  JSON.stringify(a) === JSON.stringify(b);
const text = (version?: GitVersion) =>
  version?.kind === "text" ? version.content : "";
const size = (version?: GitVersion) =>
  version?.kind === "binary"
    ? version.size
    : new TextEncoder().encode(text(version)).length;
const status = (before?: GitVersion, after?: GitVersion): GitFileStatus =>
  !before ? "added" : !after ? "deleted" : "modified";
function cwd(ctx: MockContext, input: string) {
  if (!input || input.includes("\0"))
    ctx.fail("bad_request", "path_invalid", "Invalid working directory");
  const expanded =
    input === "~"
      ? ctx.world.home
      : input.startsWith("~/")
        ? ctx.world.home + input.slice(1)
        : input;
  if (!expanded.startsWith("/"))
    ctx.fail(
      "bad_request",
      "path_not_absolute",
      `Path must be absolute: ${input}`,
    );
  return expanded.replace(/\/+$/, "") || "/";
}
function relative(ctx: MockContext, input: string) {
  if (
    !input ||
    input.startsWith("/") ||
    /^[A-Za-z]:/.test(input) ||
    input.includes("\0") ||
    input.split(/[\\/]/).includes("..")
  )
    ctx.fail("bad_request", "path_invalid", `Invalid relative path: ${input}`);
  return input.replace(/\\/g, "/").replace(/^\.\//, "");
}
function prefix(ctx: MockContext, repository: GitRepository, input: string) {
  const base = cwd(ctx, input);
  return base === repository.root
    ? ""
    : base.slice(repository.root.length + 1) + "/";
}
function filePath(
  ctx: MockContext,
  repository: GitRepository,
  base: string,
  input: string,
) {
  return prefix(ctx, repository, base) + relative(ctx, input);
}
function find(ctx: MockContext, input: string): GitRepository | undefined {
  const value = cwd(ctx, input);
  return Object.values(ctx.slice("git").repositories)
    .filter((repo) => value === repo.root || value.startsWith(`${repo.root}/`))
    .sort((a, b) => b.root.length - a.root.length)[0];
}
function repo(ctx: MockContext, input: string): GitRepository {
  const found = find(ctx, input);
  if (!found)
    ctx.fail(
      "bad_request",
      "not_a_repository",
      `Not a Git repository: ${input}`,
    );
  return found;
}
function working(ctx: MockContext, repository: GitRepository) {
  return workingFiles(
    ctx.slice("files").environments[ctx.env ?? "local"],
    repository.root,
  );
}
function lineStats(before?: GitVersion, after?: GitVersion) {
  if (before?.kind === "binary" || after?.kind === "binary")
    return { additions: 0, deletions: 0 };
  const a = text(before).split("\n"),
    b = text(after).split("\n");
  if (a[a.length - 1] === "") a.pop();
  if (b[b.length - 1] === "") b.pop();
  let start = 0,
    end = 0;
  while (start < a.length && start < b.length && a[start] === b[start]) start++;
  while (
    end < a.length - start &&
    end < b.length - start &&
    a[a.length - 1 - end] === b[b.length - 1 - end]
  )
    end++;
  const left = a.slice(start, a.length - end),
    right = b.slice(start, b.length - end);
  if (left.length === 0 || right.length === 0)
    return { additions: right.length, deletions: left.length };
  const frontier = new Map<number, number>([[1, 0]]);
  // Myers' shortest edit path counts separated hunks without counting unchanged lines.
  for (let distance = 0; distance <= left.length + right.length; distance++) {
    for (let diagonal = -distance; diagonal <= distance; diagonal += 2) {
      const previous = frontier.get(diagonal - 1) ?? 0,
        next = frontier.get(diagonal + 1) ?? 0;
      let x =
        diagonal === -distance || (diagonal !== distance && previous < next)
          ? next
          : previous + 1;
      let y = x - diagonal;
      while (x < left.length && y < right.length && left[x] === right[y]) {
        x++;
        y++;
      }
      frontier.set(diagonal, x);
      if (x >= left.length && y >= right.length)
        return {
          additions: (distance + right.length - left.length) / 2,
          deletions: (distance + left.length - right.length) / 2,
        };
    }
  }
  return { additions: right.length, deletions: left.length };
}
function changes(repository: GitRepository, work: GitFiles): GitChangedFile[] {
  return [
    ...new Set([
      ...Object.keys(repository.headFiles),
      ...Object.keys(repository.index),
      ...Object.keys(work),
    ]),
  ]
    .sort()
    .flatMap((path) => {
      const original = repository.headFiles[path],
        indexed = repository.index[path],
        current = work[path];
      const staged = !equal(original, indexed),
        unstaged = !equal(indexed, current);
      if (!staged && !unstaged) return [];
      const before = staged ? original : indexed,
        after = staged ? indexed : current;
      return [
        {
          path: `${repository.root}/${path}`,
          relative: path,
          status: !original && !indexed ? "untracked" : status(before, after),
          staged,
          unstaged,
          ...lineStats(original, current),
        },
      ];
    });
}
function index(
  ctx: MockContext,
  repository: GitRepository | undefined,
  sync = true,
  base?: string,
) {
  const scope = repository && base ? prefix(ctx, repository, base) : "";
  const all = repository
    ? changes(repository, working(ctx, repository))
        .filter((file) => file.relative.startsWith(scope))
        .map((file) => ({
          ...file,
          relative: file.relative.slice(scope.length),
        }))
    : [];
  const staged = all.filter((file) => file.staged),
    unstaged = all
      .filter((file) => file.unstaged)
      .sort(
        (a, b) =>
          Number(a.status === "untracked") - Number(b.status === "untracked"),
      );
  // docs/protocol.md: git_changed_files=1,000 per section, with uncapped totals.
  const included = new Set([
    ...staged.slice(0, 1000),
    ...unstaged.slice(0, 1000),
  ]);
  const files = all.filter((file) => included.has(file));
  return {
    branch: repository?.branch ?? null,
    head: repository?.head ?? null,
    files,
    additions: files.reduce((sum, file) => sum + file.additions, 0),
    deletions: files.reduce((sum, file) => sum + file.deletions, 0),
    truncated: staged.length > 1000 || unstaged.length > 1000,
    total: all.length,
    stagedTotal: staged.length,
    unstagedTotal: unstaged.length,
    remote: repository && sync ? "origin" : null,
    upstream: sync ? (repository?.upstream ?? null) : null,
    defaultBranch: repository && sync ? "main" : null,
    ahead: sync ? (repository?.ahead ?? 0) : 0,
    behind: sync ? (repository?.behind ?? 0) : 0,
    aheadOfDefault: sync ? (repository?.ahead ?? 0) : 0,
    headPushed: !!repository && sync && repository.ahead === 0,
  };
}
function diff(
  repository: GitRepository,
  path: string,
  before?: GitVersion,
  after?: GitVersion,
  addedStatus: GitFileStatus = "added",
) {
  const binary =
    before?.kind === "binary" ||
    after?.kind === "binary" ||
    text(before).includes("\0") ||
    text(after).includes("\0");
  // workspace.rs and git.rs: text sides past 8 MiB are not sent.
  const tooLarge =
    size(before) > 8 * 1024 * 1024 || size(after) > 8 * 1024 * 1024;
  return {
    path: `${repository.root}/${path}`,
    relative: path,
    status: !before && after ? addedStatus : status(before, after),
    original: binary || tooLarge ? "" : text(before),
    current: binary || tooLarge ? "" : text(after),
    binary,
    tooLarge,
  };
}
function stage(ctx: MockContext, repository: GitRepository, path: string) {
  const current = working(ctx, repository)[path];
  if (current) repository.index[path] = structuredClone(current);
  else delete repository.index[path];
}
function branchAllowed(
  ctx: MockContext,
  repository: GitRepository,
  name: string,
) {
  if (!name.trim())
    ctx.fail("bad_request", "branch_name_empty", "Branch name is empty");
  if (/\s|\.\.|[~^:?*\[\\]/.test(name) || name.startsWith("-"))
    ctx.fail(
      "bad_request",
      "branch_name_invalid",
      `Invalid branch name: ${name}`,
    );
  const holding = [...ctx.slice("git").runningCwds].filter(
    (value) => find(ctx, value)?.root === repository.root,
  );
  if (holding.length)
    ctx.fail(
      "busy",
      "sessions_running",
      runningInCheckout(
        [...ctx.slice("sessions").values()]
          .filter(
            (other) =>
              other.status === "running" &&
              holding.includes(other.session.worktreeCwd ?? other.session.cwd),
          )
          .map((other) => other.session.title)
          .sort(),
      ),
    );
}
function runningInCheckout(titles: string[]) {
  const quoted = titles.map((title) => `“${title}”`);
  if (quoted.length < 2)
    return `${quoted[0] ?? "A session"} is running a turn in this checkout; stop it or wait for it first`;
  const named = `${quoted.slice(0, -1).join(", ")} and ${quoted[quoted.length - 1]}`;
  return `${named} are running turns in this checkout; stop them or wait for them first`;
}
function syncAllowed(
  ctx: MockContext,
  repository: GitRepository,
  pull = false,
) {
  if (!repository.branch)
    ctx.fail(
      "bad_request",
      "detached_head",
      "HEAD is detached. Check out a branch first.",
    );
  if (!repository.upstream)
    ctx.fail(
      "bad_request",
      "no_upstream",
      pull
        ? "No upstream branch. Set an upstream before pulling."
        : "No upstream branch. Set an upstream before syncing.",
    );
}
function revision(ctx: MockContext, repository: GitRepository, sha: string) {
  if (!/^[0-9a-fA-F]{4,40}$/.test(sha))
    ctx.fail("bad_request", "commit_invalid", `Invalid commit: ${sha}`);
  const key = Object.keys(repository.revisions).find((value) =>
    value.startsWith(sha),
  );
  if (!key)
    ctx.fail("not_found", "commit_not_found", `Commit not found: ${sha}`);
  return repository.revisions[key];
}

export const gitDomain = {
  createSlice: (scenario, _workspace, world = localWorld(scenario)) => ({ git: structuredClone(gitWorld(scenario, fileWorld(scenario, world), world)) }),
  topics: {},
  methods: {
    "git.diffIndex": (ctx, params) =>
      index(ctx, find(ctx, params.cwd), params.sync !== false, params.cwd),
    "git.diffStats": (ctx, params) => {
      const repository = find(ctx, params.cwd);
      if (!repository) return { files: 0, additions: 0, deletions: 0 };
      const work = working(ctx, repository);
      const files = [
        ...new Set([
          ...Object.keys(repository.headFiles),
          ...Object.keys(work),
        ]),
      ].filter(
        (path) =>
          path.startsWith(prefix(ctx, repository, params.cwd)) &&
          !equal(repository.headFiles[path], work[path]),
      );
      return {
        files: files.length,
        additions: files.reduce(
          (n, path) =>
            n + lineStats(repository.headFiles[path], work[path]).additions,
          0,
        ),
        deletions: files.reduce(
          (n, path) =>
            n + lineStats(repository.headFiles[path], work[path]).deletions,
          0,
        ),
      };
    },
    "git.fileDiff": (ctx, params) => {
      const repository = repo(ctx, params.cwd),
        path = filePath(ctx, repository, params.cwd, params.relative);
      return {
        ...diff(
          repository,
          path,
          params.staged ? repository.headFiles[path] : repository.index[path],
          params.staged
            ? repository.index[path]
            : working(ctx, repository)[path],
          params.staged ? "added" : "untracked",
        ),
        relative: relative(ctx, params.relative),
      };
    },
    "git.history": (ctx, params) => {
      const limit = params.limit ?? 200;
      checkLimit("git_history_commits", 500, limit);
      const after = params.after ?? null;
      if (after && (after.tips.length < 1 || after.tips.length > 3 || !after.tips.every((tip) => /^([0-9a-f]{40}|[0-9a-f]{64})$/.test(tip))))
        ctx.fail("bad_request", "commit_invalid", "Invalid commit");
      const repository = find(ctx, params.cwd);
      if (!repository) return { head: null, commits: [] };
      const start = after ? repository.history.findIndex((commit) => commit.sha === after.tips[0]) : 0;
      if (start < 0) ctx.fail("not_found", "commit_not_found", "Unknown commit");
      const skip = after?.skip ?? 0;
      const page = Math.max(limit, 1);
      const walked = repository.history.slice(start + skip);
      const tips = after?.tips ?? walked.slice(0, 1).map((commit) => commit.sha);
      return {
        head: repository.head,
        commits: walked.slice(0, page).map((commit) => ({
          ...commit,
          head: commit.sha === repository.head,
        })),
        ...(walked.length > page ? { next: { tips, skip: skip + page } } : {}),
      };
    },
    "git.commitAuthors": (ctx, params) => {
      checkLimit("emails", 500, params.emails.length);
      if (!find(ctx, params.cwd)) return { authors: [] };
      const emails = [...new Set(params.emails.map((email) => email.trim().toLowerCase()))];
      return {
        authors: emails.flatMap((email) => {
          const author = DEMO_AUTHORS[email];
          return author ? [{ email, ...author }] : [];
        }),
      };
    },
    "git.commitDetails": (ctx, params) => {
      const repository = repo(ctx, params.cwd);
      if (!/^([0-9a-fA-F]{4,40}|[0-9a-fA-F]{64})$/.test(params.sha))
        ctx.fail("bad_request", "commit_invalid", `Invalid commit: ${params.sha}`);
      const key = Object.keys(repository.revisions).find((value) => value.startsWith(params.sha));
      if (!key) return ctx.fail("not_found", "commit_not_found", `Commit not found: ${params.sha}`);
      const saved = repository.revisions[key], commit = repository.history.find((listed) => listed.sha === key);
      const split = saved.message.indexOf("\n\n");
      const whole = new TextEncoder().encode(split < 0 ? "" : saved.message.slice(split + 2).trimEnd());
      const truncated = whole.length > COMMIT_BODY_BYTES;
      return {
        body: new TextDecoder().decode(whole.slice(0, COMMIT_BODY_BYTES)).replace(/\uFFFD$/, ""),
        truncated,
        committer: saved.committer ?? { name: commit?.author ?? "", email: commit?.authorEmail ?? "", timestamp: commit?.timestamp ?? 0 },
      };
    },
    "git.commitFiles": (ctx, params) => {
      const repository = repo(ctx, params.cwd),
        saved = revision(ctx, repository, params.sha);
      return {
        files: changes(
          { ...repository, headFiles: saved.before, index: saved.after },
          saved.after,
        )
          .filter((file) =>
            file.relative.startsWith(prefix(ctx, repository, params.cwd)),
          )
          .map((file) => ({
            ...file,
            relative: file.relative.slice(
              prefix(ctx, repository, params.cwd).length,
            ),
            staged: false,
            unstaged: false,
          })),
      };
    },
    "git.commitFileDiff": (ctx, params) => {
      const repository = repo(ctx, params.cwd),
        saved = revision(ctx, repository, params.sha),
        path = filePath(ctx, repository, params.cwd, params.relative);
      return {
        ...diff(repository, path, saved.before[path], saved.after[path]),
        relative: relative(ctx, params.relative),
      };
    },
    "git.stageFile": (ctx, params) => {
      const repository = repo(ctx, params.cwd);
      stage(
        ctx,
        repository,
        filePath(ctx, repository, params.cwd, params.relative),
      );
      return {};
    },
    "git.stageContents": (ctx, params) => {
      const actual = new TextEncoder().encode(params.contents).length;
      checkLimit("max_text_file_bytes", 8388608, actual);
      const repository = repo(ctx, params.cwd);
      repository.index[filePath(ctx, repository, params.cwd, params.relative)] =
        {
          kind: "text",
          content: params.contents,
        };
      return {};
    },
    "git.stageAll": (ctx, params) => {
      const repository = repo(ctx, params.cwd);
      const work = working(ctx, repository),
        scope = prefix(ctx, repository, params.cwd);
      for (const path of new Set([
        ...Object.keys(repository.index),
        ...Object.keys(work),
      ])) {
        if (!path.startsWith(scope)) continue;
        if (work[path]) repository.index[path] = structuredClone(work[path]);
        else delete repository.index[path];
      }
      return {};
    },
    "git.unstageFile": (ctx, params) => {
      const repository = repo(ctx, params.cwd),
        path = filePath(ctx, repository, params.cwd, params.relative);
      if (repository.headFiles[path])
        repository.index[path] = structuredClone(repository.headFiles[path]);
      else delete repository.index[path];
      return {};
    },
    "git.unstageAll": (ctx, params) => {
      const repository = repo(ctx, params.cwd);
      const scope = prefix(ctx, repository, params.cwd);
      for (const path of new Set([
        ...Object.keys(repository.headFiles),
        ...Object.keys(repository.index),
      ])) {
        if (!path.startsWith(scope)) continue;
        if (repository.headFiles[path])
          repository.index[path] = structuredClone(repository.headFiles[path]);
        else delete repository.index[path];
      }
      return {};
    },
    "git.discardFile": (ctx, params) => {
      const repository = repo(ctx, params.cwd),
        path = filePath(ctx, repository, params.cwd, params.relative);
      writeFile(ctx, `${repository.root}/${path}`, repository.index[path]);
      return {};
    },
    "git.discardAll": (ctx, params) => {
      const repository = repo(ctx, params.cwd),
        work = working(ctx, repository);
      for (const path of new Set([
        ...Object.keys(work),
        ...Object.keys(repository.index),
      ]))
        if (path.startsWith(prefix(ctx, repository, params.cwd)))
          writeFile(ctx, `${repository.root}/${path}`, repository.index[path]);
      return {};
    },
    "git.commit": (ctx, params) => {
      const repository = repo(ctx, params.cwd);
      if (!params.message.trim())
        ctx.fail("bad_request", "message_empty", "Commit message is empty");
      if (
        !params.amend &&
        Object.keys(repository.headFiles).length ===
          Object.keys(repository.index).length &&
        Object.keys(repository.index).every((path) =>
          equal(repository.headFiles[path], repository.index[path]),
        )
      )
        ctx.fail("internal", undefined, "Nothing to commit");
      const sha = (++ctx.slice("git").sequence).toString(16).padEnd(40, "0"),
        before = structuredClone(
          params.amend
            ? repository.revisions[repository.head].before
            : repository.headFiles,
        );
      repository.revisions[sha] = {
        before,
        after: structuredClone(repository.index),
        message: params.message,
      };
      const previous = repository.head;
      const parents = params.amend
        ? (repository.history.find((commit) => commit.sha === previous)
            ?.parents ?? [])
        : [previous];
      repository.head = sha;
      repository.headFiles = structuredClone(repository.index);
      repository.ahead++;
      for (const commit of repository.history) {
        commit.head = false;
        commit.refs = commit.refs.filter(
          (ref) => ref.name !== repository.branch,
        );
      }
      repository.history.unshift({
        sha,
        shortSha: sha.slice(0, 7),
        parents,
        author: "Demo Developer",
        authorEmail: DEMO_AUTHOR_EMAIL,
        timestamp: 1791450000 + ctx.slice("git").sequence,
        subject: params.message.split("\n")[0],
        refs: repository.branch
          ? [{ name: repository.branch, kind: "local" }]
          : [],
        head: true,
      });
      return {};
    },
    "git.headMessage": (ctx, params) => {
      const repository = repo(ctx, params.cwd);
      return { message: repository.revisions[repository.head].message };
    },
    "git.stagedContext": (ctx, params) => {
      const repository = repo(ctx, params.cwd),
        changed = changes(repository, working(ctx, repository)),
        staged = changed.filter((file) => file.staged),
        selected = staged.length ? staged : changed;
      if (!selected.length)
        ctx.fail("bad_request", "nothing_to_summarize", "Nothing to summarize");
      return {
        branch: repository.branch,
        summary: selected
          .map((file) => `${file.status} ${file.relative}`)
          .join("\n"),
        patch: selected
          .map((file) => {
            const value = diff(
              repository,
              file.relative,
              repository.headFiles[file.relative],
              staged.length
                ? repository.index[file.relative]
                : working(ctx, repository)[file.relative],
            );
            return `--- ${file.relative}\n${value.original}\n+++ ${file.relative}\n${value.current}`;
          })
          .join("\n"),
      };
    },
    "git.rangeContext": (ctx, params) => {
      const repository = repo(ctx, params.cwd);
      if (!repository.branch)
        ctx.fail("bad_request", "detached_head", "HEAD is detached");
      const saved = revision(ctx, repository, repository.head);
      const selected = changes(
        { ...repository, headFiles: saved.before, index: saved.after },
        saved.after,
      );
      return {
        base: "main",
        head: repository.branch!,
        commitSummary: repository.history
          .slice(0, Math.max(1, repository.ahead))
          .map((commit) => commit.subject)
          .join("\n"),
        diffSummary: selected
          .map((file) => `${file.status} ${file.relative}`)
          .join("\n"),
        diffPatch: selected
          .map((file) => {
            const value = diff(
              repository,
              file.relative,
              saved.before[file.relative],
              saved.after[file.relative],
            );
            return `--- ${file.relative}\n${value.original}\n+++ ${file.relative}\n${value.current}`;
          })
          .join("\n"),
      };
    },
    "git.push": (ctx, params) => {
      const repository = repo(ctx, params.cwd);
      if (!repository.branch)
        ctx.fail(
          "bad_request",
          "detached_head",
          "HEAD is detached. Check out a branch first.",
        );
      if (ctx.scenario === "stress" && !repository.upstream)
        ctx.fail(
          "bad_request",
          "no_upstream",
          "No upstream branch. Set an upstream before pushing.",
        );
      repository.upstream ??= `origin/${repository.branch}`;
      repository.ahead = 0;
      return {};
    },
    "git.pull": (ctx, params) => {
      const repository = repo(ctx, params.cwd);
      syncAllowed(ctx, repository, true);
      repository.behind = 0;
      return {};
    },
    "git.sync": (ctx, params) => {
      const repository = repo(ctx, params.cwd);
      syncAllowed(ctx, repository);
      repository.ahead = 0;
      repository.behind = 0;
      return {};
    },
    "git.prStatus": (ctx, params) => {
      const repository = repo(ctx, params.cwd);
      if (!repository.branch)
        ctx.fail("bad_request", "detached_head", "HEAD is detached");
      return { pr: repository.gh ? repository.pr : null };
    },
    "git.prCreate": (ctx, params) => {
      const repository = repo(ctx, params.cwd);
      if (!params.title.trim())
        ctx.fail("bad_request", "title_empty", "Pull request title is empty");
      if (!repository.gh)
        ctx.fail(
          "unavailable",
          "gh_not_installed",
          "GitHub CLI is not installed. Install gh before opening a pull request.",
        );
      const url = `https://github.com/demo/${repository.projectId}/pull/43`;
      repository.pr = { number: 43, title: params.title, url, state: "open" };
      return { url };
    },
    "git.branches": (ctx, params) => {
      const repository = find(ctx, params.cwd);
      // BE git.rs `branches`: outside a repository the list is empty and `current` is absent.
      return {
        ...(repository ? { current: repository.branch ?? repository.head.slice(0, 7) } : {}),
        detached: !!repository && !repository.branch,
        branches:
          repository?.branches
            .map((name) => {
              const elsewhere = Object.values(ctx.slice("git").repositories).find(
                (other) =>
                  other.projectId === repository.projectId &&
                  other.root !== repository.root &&
                  other.branch === name,
              );
              return {
                name,
                current: repository.branch === name,
                ...(elsewhere ? { worktree: elsewhere.root } : {}),
              };
            })
            .sort((a, b) => Number(b.current) - Number(a.current)) ?? [],
      };
    },
    "git.checkout": (ctx, params) => {
      const repository = repo(ctx, params.cwd);
      branchAllowed(ctx, repository, params.name);
      if (!repository.branches.includes(params.name))
        ctx.fail(
          "not_found",
          "branch_not_found",
          `Branch not found: ${params.name}`,
        );
      if (repository.branch === params.name) return { branch: params.name };
      const commit = repository.history.find((commit) =>
        commit.refs.some(
          (ref) => ref.kind === "local" && ref.name === params.name,
        ),
      );
      if (commit) {
        const work = working(ctx, repository);
        const target = repository.revisions[commit.sha].after;
        const changedPaths = new Set([...Object.keys(repository.headFiles), ...Object.keys(target)]
          .filter(path => !equal(repository.headFiles[path], target[path])));
        if (changes(repository, work).some(file => changedPaths.has(file.relative)))
          ctx.fail("conflict", "local_changes", "Your local changes would be overwritten. Commit or stash them first.");
        repository.head = commit.sha;
        repository.headFiles = structuredClone(target);
        for (const path of changedPaths) {
          if (target[path]) repository.index[path] = structuredClone(target[path]);
          else delete repository.index[path];
          writeFile(ctx, `${repository.root}/${path}`, target[path]);
        }
      }
      repository.branch = params.name;
      repository.upstream = `origin/${params.name}`;
      return { branch: params.name };
    },
    "git.createBranch": (ctx, params) => {
      const repository = repo(ctx, params.cwd);
      branchAllowed(ctx, repository, params.name);
      if (repository.branches.includes(params.name))
        ctx.fail(
          "conflict",
          "branch_exists",
          `Branch already exists: ${params.name}`,
        );
      repository.branches.push(params.name);
      repository.history
        .find((commit) => commit.sha === repository.head)
        ?.refs.push({ name: params.name, kind: "local" });
      repository.branch = params.name;
      repository.upstream = null;
      return { branch: params.name };
    },
    "git.stash": (ctx, params) => {
      const repository = repo(ctx, params.cwd),
        work = working(ctx, repository);
      for (const path of new Set([
        ...Object.keys(work),
        ...Object.keys(repository.headFiles),
      ]))
        writeFile(ctx, `${repository.root}/${path}`, repository.headFiles[path]);
      repository.index = structuredClone(repository.headFiles);
      return {};
    },
  },
} satisfies MockDomain;
