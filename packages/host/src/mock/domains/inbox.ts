import type {
  InboxItem,
  InboxQuery,
  InboxSnapshot,
  InboxThread,
  ItemRef,
} from "@minicode/protocol";
import { inboxFixtures } from "../inboxFixtures";
import type { MockContext, MockDomain } from "../state";
import { mediaUrl, mediaBytes } from "../inboxFixtures";
import { holdInboxBlob, releaseInboxBlob } from "./blobs";
import { checkLimit } from "../../errors";

type Fixture = ReturnType<typeof inboxFixtures>;
declare module "../state" {
  interface MockSlices {
    inbox: Fixture & {
      revision: number;
      media: Record<string, () => void>;
      threads: Record<string, InboxThread>;
    };
  }
}
function unsupported(
  ctx: MockContext,
  provider: string,
  operation: string,
): never {
  return ctx.fail(
    "unsupported",
    "inbox_unsupported",
    `${provider} does not support ${operation}`,
  );
}
function provider(ctx: MockContext, name: string, operation: string) {
  if (name !== "github" && name !== "gitlab") unsupported(ctx, name, operation);
  return name as "github" | "gitlab";
}
function available(ctx: MockContext, name: string, operation: string) {
  const id = provider(ctx, name, operation),
    state = ctx.slice("inbox");
  if (!state.status[id].connected)
    ctx.fail(
      "unavailable",
      undefined,
      `Connect ${id} to use ${operation}`,
    );
  if (state.snapshot.errors[id])
    ctx.fail("unavailable", "rate_limited", state.snapshot.errors[id]);
  return id;
}
function item(ctx: MockContext, name: string, ref: ItemRef, operation: string) {
  available(ctx, name, operation);
  if (!ref.repo || (ref.kind !== "issue" && ref.kind !== "pr") || !ref.number)
    ctx.fail(
      "bad_request",
      undefined,
      "Supply a repository, issue/pr kind and item number",
    );
  const found = ctx
    .slice("inbox")
    .items.find(
      (item) =>
        item.provider === name &&
        item.repo.toLowerCase() === ref.repo!.toLowerCase() &&
        item.kind === ref.kind &&
        item.number === ref.number,
    );
  if (!found)
    ctx.fail(
      "not_found",
      undefined,
      `Unknown ${name} item ${ref.repo}#${ref.number}`,
    );
  return found;
}
function filtered(items: InboxItem[], query: InboxQuery) {
  const search = query.search?.trim().toLowerCase() ?? "";
  return items.filter(
    (item) =>
      (query.state === "all" || item.state === "open") &&
      (!query.assignedToMe ||
        item.assignees.some((person) => person.login === "demo")) &&
      (!search ||
        `${item.title} ${item.repo} ${item.number} ${item.labels.map((label) => label.name).join(" ")}`
          .toLowerCase()
          .includes(search)),
  );
}
// crates/features/forges/src/github/parse.rs: SEARCH_PAGE, SEARCH_RESULTS.
const SEARCH_PAGE = 100;
const SEARCH_RESULTS = 1_000;
// crates/workflows/inbox/src/work_items.rs: MAX_MARK_READ.
const MAX_MARK_READ = 100;
/** GitHub's page `page` of `items`, newest first, as one search, and the cursor after it. */
function githubPage(items: InboxItem[], page: number) {
  const sorted = [...items].sort((a, b) => Date.parse(b.updatedAt) - Date.parse(a.updatedAt));
  const total = sorted.length;
  return {
    items: sorted.slice((page - 1) * SEARCH_PAGE, page * SEARCH_PAGE),
    next: page * SEARCH_PAGE < Math.min(total, SEARCH_RESULTS) ? `${page + 1}:0` : undefined,
    capped: total > SEARCH_RESULTS
      ? `GitHub search lists at most the ${SEARCH_RESULTS} most recently updated pull requests: max_inbox_search_results=${SEARCH_RESULTS}, asked for ${total}`
      : undefined,
  };
}
function key(item: InboxItem) {
  return `${item.provider}:${item.repo.toLowerCase()}:${item.kind}:${item.number}`;
}
function snapshot(ctx: MockContext): InboxSnapshot {
  const state = ctx.slice("inbox");
  return {
    ...state.snapshot,
    items: state.items
      .filter(
        (item) =>
          state.status[item.provider as "github" | "gitlab"].connected &&
          !state.snapshot.errors[item.provider],
      )
      .map((item) => ({
        ...item,
        // GitHub's dot is its notification thread's unread state (D247).
        unseen:
          item.provider === "github"
            ? item.unread === true
            : state.snapshot.seen.seeded &&
              (state.snapshot.seen.items[key(item)] ?? -1) <
                (Date.parse(item.updatedAt) || 0),
      })),
  };
}
function changed(ctx: MockContext) {
  const state = ctx.slice("inbox");
  ctx.publish("inbox", () => true, {
    kind: "event",
    data: snapshot(ctx),
    cursor: String(++state.revision),
  });
}
function urlLength(url: string) {
  const actual = new TextEncoder().encode(url).length;
  checkLimit("max_url_bytes", 8192, actual);
}
export const inboxDomain = {
  createSlice: (scenario, _workspace, world) => ({
    inbox: {
      ...inboxFixtures(scenario, world),
      revision: 1,
      media: {},
      threads: {},
    },
  }),
  methods: {
    "inbox.status": (ctx, { provider: name }) =>
      structuredClone(ctx.slice("inbox").status[provider(ctx, name, "status")]),
    "inbox.configure": (ctx, params) => {
      const id = provider(ctx, params.provider, "configure");
      if (id !== "gitlab") unsupported(ctx, id, "configure");
      // crates/features/forges/src/gitlab/mod.rs:67-99, normalize_url.
      const input = params.url?.trim() || "https://gitlab.com";
      const raw = input.includes("://") ? input : "https://" + input;
      if (
        !/^https?:\/\/[^\s/@?#\\]+(?:\/[^\s@?#\\]*)?$/.test(raw) ||
        raw
          .split("/")
          .slice(3)
          .some((part) => /^(?:\.|\.\.|%2e|%2e%2e|%2e\.|\.%2e)$/i.test(part))
      )
        ctx.fail(
          "bad_request",
          undefined,
          "Enter a GitLab HTTP or HTTPS URL without credentials, query, fragment or dot segments",
        );
      const status = {
        connected: !!params.token.trim(),
        url: raw
          .replace(/\/+$/, "")
          .replace(/\/api\/v4$/, "")
          .replace(/\/+$/, ""),
      };
      ctx.slice("inbox").status.gitlab = status;
      changed(ctx);
      return status;
    },
    "inbox.item": (ctx, params) => {
      if (params.provider !== "github")
        unsupported(ctx, params.provider, "item");
      return structuredClone(item(ctx, params.provider, params.ref, "item"));
    },
    "inbox.details": (ctx, params) => {
      item(ctx, params.provider, params.ref, "details");
      return structuredClone(ctx.slice("inbox").details);
    },
    "inbox.thread": (ctx, params) => {
      const found = item(ctx, params.provider, params.ref, "thread");
      const state = ctx.slice("inbox");
      return structuredClone(state.threads[key(found)] ?? state.thread);
    },
    "inbox.comment": (ctx, params) => {
      const found = item(ctx, params.provider, params.ref, "comment");
      if (params.provider === "gitlab" && params.replyTo?.trim())
        unsupported(ctx, params.provider, "replies");
      if (!params.body.trim())
        ctx.fail("bad_request", undefined, "A comment must not be empty");
      const state = ctx.slice("inbox"),
        id = crypto.randomUUID(),
        url = found.url + "#issuecomment-" + id;
      const thread = (state.threads[key(found)] ??= structuredClone(
        state.thread,
      ));
      thread.comments.push({
        id,
        kind: "comment",
        author: "demo",
        authorAvatarUrl: state.details.authorAvatarUrl,
        body: params.body.trim(),
        createdAt: new Date(ctx.scheduler.now()).toISOString(),
        url,
        state: "",
        path: "",
        line: null,
        resolved: false,
        threadId: params.replyTo ?? "",
        replies: [],
      });
      found.updatedAt = new Date(
        Math.max(ctx.scheduler.now(), Date.parse(found.updatedAt) + 1),
      ).toISOString();
      changed(ctx);
      return url;
    },
    "inbox.diff": (ctx, params) => {
      const found = item(ctx, params.provider, params.ref, "diff");
      if (found.kind !== "pr") unsupported(ctx, params.provider, "issue diff");
      return structuredClone(ctx.slice("inbox").diff);
    },
    "inbox.github.prAction": (ctx, params) => {
      const found = item(ctx, "github", { ...params, kind: "pr" }, "prAction");
      if (params.action === "unknown")
        unsupported(ctx, "github", "unknown PR action");
      if (params.action === "draft" || params.action === "ready")
        found.draft = params.action === "draft";
      else
        found.state =
          params.action === "close"
            ? "closed"
            : params.action === "reopen"
              ? "open"
              : "merged";
      changed(ctx);
      return structuredClone(found);
    },
    "inbox.github.prChecks": (ctx, params) => {
      item(ctx, "github", { ...params, kind: "pr" }, "prChecks");
      return structuredClone(ctx.slice("inbox").checks);
    },
    "inbox.github.checkDetails": (ctx) =>
      structuredClone(ctx.slice("inbox").checkDetails),
    "inbox.list": (ctx, { projects, query, cursors }) => {
      if (query.state !== "open" && query.state !== "all")
        ctx.fail(
          "bad_request",
          undefined,
          "Inbox state must be open or all",
        );
      const state = ctx.slice("inbox"),
        paths = new Set(
          projects.map((project) => project.path.replace(/\/$/, "")),
        );
      // Every provider lists the projects' repositories.
      const listed = [...state.items, ...state.older].filter(
        (item) =>
          paths.has(item.projectPath) &&
          state.status[item.provider as "github" | "gitlab"].connected &&
          !state.snapshot.errors[item.provider],
      );
      const shown = filtered(listed, query);
      const github = shown.filter((item) => item.provider === "github");
      const cursor = cursors?.github;
      if (cursors && Object.keys(cursors).length > 0) {
        if (!cursor) return { items: [], errors: {} };
        const page = Number(cursor.split(":")[0]);
        if (!Number.isInteger(page) || page < 2 || (page - 1) * SEARCH_PAGE >= SEARCH_RESULTS)
          return { items: [], errors: { github: `Invalid inbox cursor: ${cursor}` } };
        const found = githubPage(github, page);
        return {
          items: structuredClone(found.items),
          errors: {},
          ...(found.capped ? { capped: { github: found.capped } } : {}),
          ...(found.next ? { next: { github: found.next } } : {}),
        };
      }
      const first = githubPage(github, 1);
      return {
        items: structuredClone([
          ...first.items,
          ...shown.filter((item) => item.provider !== "github"),
        ]),
        errors: structuredClone(state.snapshot.errors),
        ...(first.capped ? { capped: { github: first.capped } } : {}),
        ...(first.next ? { next: { github: first.next } } : {}),
      };
    },
    "inbox.markRead": (ctx, { provider: name, notificationIds }) => {
      available(ctx, name, "notifications");
      if (name !== "github") unsupported(ctx, name, "notifications");
      const ids = [...new Set(notificationIds)];
      checkLimit("max_inbox_mark_read", MAX_MARK_READ, ids.length);
      const invalid = ids.find((id) => !/^\d{1,20}$/.test(id));
      if (invalid !== undefined)
        ctx.fail("bad_request", undefined, `Invalid notification thread: ${invalid}`);
      const state = ctx.slice("inbox");
      for (const item of [...state.items, ...state.older])
        if (item.notificationId && ids.includes(item.notificationId)) {
          item.unread = false;
          delete item.notificationId;
        }
      changed(ctx);
      return {};
    },
    "inbox.seen.mark": (ctx, { entries }) => {
      const seen = ctx.slice("inbox").snapshot.seen;
      for (const entry of entries)
        seen.items[entry.key] = Math.max(
          seen.items[entry.key] ?? 0,
          Date.parse(entry.updatedAt) || 0,
        );
      changed(ctx);
      return structuredClone(seen);
    },
    "inbox.media.fetch": (ctx, { url }) => {
      urlLength(url);
      if (url !== mediaUrl)
        ctx.fail(
          "bad_request",
          undefined,
          "Only the mock inbox attachment is available",
        );
      const media = ctx.slice("inbox").media,
        count = Object.keys(media).length + 1;
      // crates/workflows/inbox/src/media.rs:51-55.
      checkLimit("inbox_media_blobs", 8, count);
      const result = holdInboxBlob(ctx, mediaBytes);
      media[result.blobId] = ctx.scheduler.setTimeout(() => {
        releaseInboxBlob(ctx, result.blobId);
        delete media[result.blobId];
      }, 120000);
      return result;
    },
    "inbox.media.release": (ctx, { blobId }) => {
      const media = ctx.slice("inbox").media;
      if (media[blobId]) {
        media[blobId]();
        releaseInboxBlob(ctx, blobId);
        delete media[blobId];
      }
      return {};
    },
    "links.preview": (ctx, { url }) => {
      urlLength(url);
      return /^https?:\/\//.test(url)
        ? structuredClone(ctx.slice("inbox").preview)
        : { title: null, faviconDataUrl: null };
    },
  },
  topics: {
    inbox: (ctx, _params, sink) => {
      sink.snapshot(snapshot(ctx), String(ctx.slice("inbox").revision));
      return { close() {} };
    },
  },
} satisfies MockDomain;
