import { expect, it } from "vitest";
import type { InboxSnapshot, SessionSync } from "@minicode/protocol";
import { createMockHost, createManualScheduler } from "../index";
import { createWireValidator } from "../validate.testHelpers";
import { WORLD } from "../world";
import { mediaUrl, mediaBytes } from "../inboxFixtures";
import { imageBytes, storedGitlabUrl } from "../sessionFixtures";
import { decodeBase64 } from "../base64";

const projects = WORLD.demo.map((project) => ({ path: project.cwd }));
const query = { assignedToMe: false, state: "all" as const, search: "" };
function setup(
  scenario: "demo" | "empty" | "stress" = "demo",
  validate = true,
) {
  const scheduler = createManualScheduler();
  const host = createMockHost({
    scenario,
    scheduler,
    ...(validate ? { validate: createWireValidator() } : {}),
  });
  return { host, scheduler };
}
// Defects: a provider lists beyond the projects' repositories, or lists anything with no project.
it("lists both providers for the projects' repositories only and applies state, assignment and search filters", async () => {
  const { host } = setup();
  const list = await host.call("inbox.list", { projects, query });
  expect(new Set(list.items.map((item) => item.provider))).toEqual(new Set(["github", "gitlab"]));
  expect(new Set(list.items.map((item) => item.projectPath))).toEqual(
    new Set(projects.map((project) => project.path)),
  );
  const none = await host.call("inbox.list", { projects: [], query });
  expect(none.items).toEqual([]);
  const one = await host.call("inbox.list", { projects: [projects[0]], query });
  expect(new Set(one.items.map((item) => item.projectPath))).toEqual(new Set([projects[0].path]));
  const assigned = await host.call("inbox.list", {
    projects: [projects[0]],
    query: { ...query, state: "open", assignedToMe: true },
  });
  expect(assigned.items).toHaveLength(2);
  expect(
    assigned.items.every((item) => item.kind === "pr" && item.state === "open"),
  ).toBe(true);
  const searched = await host.call("inbox.list", {
    projects: [projects[0]],
    query: { ...query, search: "keyboard" },
  });
  expect(searched.items.length).toBeGreaterThan(0);
  expect(searched.items.every((item) => item.title.includes("keyboard"))).toBe(true);
  expect(list.capped).toBeUndefined();
});
it("comments replay once, stay with their item, and record monotonic seen marks", async () => {
  const { host, scheduler } = setup();
  const values: InboxSnapshot[] = [];
  const sub = host.subscribe(
    "inbox",
    {},
    {
      snapshot: (value) => values.push(value),
      event: (value) => values.push(value),
    },
  );
  scheduler.advance(0);
  const item = values[0].items[0],
    ref = {
      cwd: item.projectPath,
      repo: item.repo,
      kind: "pr" as const,
      number: item.number,
    };
  expect(
    (await host.call("inbox.details", { provider: "github", ref })).body,
  ).toContain(mediaUrl);
  const command = { commandId: "inbox-comment-1" },
    params = { provider: "github", ref, body: "  Keep focus visible  " };
  const first = await host.call("inbox.comment", params, command);
  expect(await host.call("inbox.comment", params, command)).toBe(first);
  scheduler.advance(0);
  // The user's own comment leaves the GitHub thread read: the dot is the thread's (D247).
  expect(
    values
      .at(-1)!
      .items.find(
        (row) => row.number === ref.number && row.provider === "github",
      )!.unseen,
  ).toBe(false);
  const thread = await host.call("inbox.thread", { provider: "github", ref });
  expect(
    thread.comments
      .map((comment) => comment.body)
      .filter((body) => body === "Keep focus visible"),
  ).toHaveLength(1);
  expect(
    (await host.call("inbox.thread", { provider: "gitlab", ref })).comments,
  ).toHaveLength(1);
  const updatedAt = values.at(-1)!.items[0].updatedAt,
    key = `github:${ref.repo}:pr:${ref.number}`;
  await host.call("inbox.seen.mark", {
    entries: [
      { key, updatedAt },
      { key, updatedAt: "invalid" },
    ],
  });
  scheduler.advance(0);
  expect(values.at(-1)!.seen.items[key]).toBe(Date.parse(updatedAt));
  expect(values.at(-1)!.items[0].unseen).toBe(false);
  host.simulateReconnect();
  scheduler.advance(0);
  expect(values.at(-1)!.seen.items[key]).toBe(Date.parse(updatedAt));
  const before = values.length;
  sub.close();
  await host.call("inbox.seen.mark", { entries: [{ key, updatedAt }] });
  scheduler.advance(0);
  expect(values).toHaveLength(before);
});
it("PR actions, checks and diffs answer with wire data; unsupported operations name the provider", async () => {
  const { host } = setup(),
    cwd = projects[0].path,
    repo = "minicode/minicode",
    number = 42;
  expect(
    (
      await host.call("inbox.github.prChecks", { cwd, repo, number })
    ).checks.map((check) => check.state),
  ).toEqual(["pass", "pass"]);
  expect(
    (await host.call("inbox.github.checkDetails", { cwd, repo, jobId: "101" }))
      .steps,
  ).toHaveLength(1);
  expect(
    (
      await host.call("inbox.diff", {
        provider: "gitlab",
        ref: { repo, kind: "pr", number },
      })
    ).patch,
  ).toContain("compact = true");
  expect(
    (
      await host.call("inbox.github.prAction", {
        cwd,
        repo,
        number,
        action: "close",
      })
    ).state,
  ).toBe("closed");
  await expect(
    host.call("inbox.item", {
      provider: "gitlab",
      ref: { repo, kind: "pr", number },
    }),
  ).rejects.toMatchObject({
    wire: {
      code: "unsupported",
      reason: "inbox_unsupported",
      message: "gitlab does not support item",
    },
  });
  await expect(
    host.call("inbox.configure", { provider: "github", token: "secret" }),
  ).rejects.toMatchObject({
    wire: { code: "unsupported", reason: "inbox_unsupported" },
  });
  await expect(
    host.call("inbox.status", { provider: "linear" }),
  ).rejects.toMatchObject({
    wire: { code: "unsupported", reason: "inbox_unsupported" },
  });
});
it("stress isolates GitLab's error and exposes diff/thread truncation without hiding GitHub", async () => {
  const { host } = setup("stress");
  const list = await host.call("inbox.list", { projects, query });
  expect(list.errors).toEqual({
    gitlab: "GitLab rate limit reached: API rate limit exceeded for user ID 1. The Inbox asks again in 60 s.",
  });
  expect(list.capped?.github).toMatch(/max_inbox_search_results=1000, asked for 1156$/);
  expect(list.items.length).toBeGreaterThan(0);
  expect(list.items.every((item) => item.provider === "github")).toBe(true);
  const ref = {
    repo: list.items[0].repo,
    kind: "pr" as const,
    number: list.items[0].number,
  };
  expect(
    (await host.call("inbox.diff", { provider: "github", ref })).truncated,
  ).toBe(true);
  expect(
    (await host.call("inbox.thread", { provider: "github", ref })).truncated,
  ).toBe(true);
});
it("configure deletes credentials, does not return tokens, and leaves the other provider connected", async () => {
  const { host } = setup();
  expect(
    await host.call("inbox.configure", {
      provider: "gitlab",
      url: "https://gitlab.example.invalid",
      token: "secret",
    }),
  ).toEqual({ connected: true, url: "https://gitlab.example.invalid" });
  await host.call("inbox.configure", { provider: "gitlab", token: "" });
  expect(
    (await host.call("inbox.status", { provider: "gitlab" })).connected,
  ).toBe(false);
  expect(
    (await host.call("inbox.list", { projects, query })).items.every(
      (item) => item.provider === "github",
    ),
  ).toBe(true);
  expect(
    (await setup("empty").host.call("inbox.list", { projects: [], query }))
      .items,
  ).toEqual([]);
});
it("GitLab configure keeps self-hosted subpaths and normalizes API URLs without accepting credentialed or traversal URLs", async () => {
  const { host } = setup();
  expect(
    await host.call("inbox.configure", {
      provider: "gitlab",
      url: "gitlab.example.invalid/team/api/v4/",
      token: "secret",
    }),
  ).toEqual({ connected: true, url: "https://gitlab.example.invalid/team" });
  expect(
    await host.call("inbox.configure", { provider: "gitlab", token: "" }),
  ).toEqual({ connected: false, url: "https://gitlab.com" });
  for (const url of [
    "https://user:secret@gitlab.example.invalid",
    "https://gitlab.example.invalid/%2e%2e/team",
  ])
    await expect(
      host.call("inbox.configure", {
        provider: "gitlab",
        url,
        token: "secret",
      }),
    ).rejects.toMatchObject({ wire: { code: "bad_request" } });
});
it("media holds eight readable blobs, releases explicitly or after two minutes, and cannot release session-owned data", async () => {
  const { host, scheduler } = setup();
  const media = await Promise.all(
    Array.from({ length: 8 }, () =>
      host.call("inbox.media.fetch", { url: mediaUrl }),
    ),
  );
  expect(
    decodeBase64(
      (await host.call("blobs.read", { id: media[0].blobId, offset: 0 })).data,
    ),
  ).toEqual(mediaBytes);
  await expect(
    host.call("inbox.media.fetch", { url: mediaUrl }),
  ).rejects.toMatchObject({
    wire: {
      code: "limit_exceeded",
      message: "inbox_media_blobs=8, asked for 9",
    },
  });
  await host.call("inbox.media.release", { blobId: media[0].blobId });
  await expect(
    host.call("blobs.read", { id: media[0].blobId, offset: 0 }),
  ).rejects.toMatchObject({ wire: { code: "not_found" } });
  await host.call("inbox.media.fetch", { url: mediaUrl });
  scheduler.advance(120000);
  await expect(
    host.call("blobs.read", { id: media[1].blobId, offset: 0 }),
  ).rejects.toMatchObject({ wire: { code: "not_found" } });
  const id = "00000000-0000-4000-8000-000000000001";
  await host.call("inbox.media.release", { blobId: id });
  expect((await host.call("blobs.read", { id, offset: 0 })).size).toBe(
    imageBytes.length,
  );
});
it("production-mode limits name the UTF-8 URL size", async () => {
  const { host } = setup("demo", false);
  await expect(
    host.call("links.preview", { url: "x".repeat(8193) }),
  ).rejects.toMatchObject({
    wire: {
      code: "limit_exceeded",
      message: "max_url_bytes=8192, asked for 8193",
    },
  });
  expect(
    await host.call("links.preview", { url: "javascript:alert(1)" }),
  ).toEqual({ title: null, faviconDataUrl: null });
});
it("the stored GitLab reference is present only in a demo session, not in inbox items", async () => {
  const { host, scheduler } = setup();
  let sync: SessionSync | undefined;
  const sub = host.subscribe(
    "session",
    { sessionId: "session-1" },
    {
      snapshot: (value) => {
        sync = value;
      },
      event() {},
    },
  );
  scheduler.advance(0);
  if (sync?.kind !== "snapshot")
    throw new Error("Expected a stored session snapshot");
  expect(sync.value.session.inboxAsk?.provider).toBe("gitlab");
  expect(
    sync.value.session.blocks?.some(
      (block) =>
        block.role === "user" &&
        typeof block.text === "string" &&
        block.text.includes(storedGitlabUrl),
    ),
  ).toBe(true);
  sub.close();
  expect(
    (await host.call("inbox.list", { projects, query })).items.some(
      (item) => item.url === storedGitlabUrl,
    ),
  ).toBe(false);
});
it("pages GitHub's search of the projects' repositories by cursor until its 1,000 results", async () => {
  const { host } = setup("stress");
  const first = await host.call("inbox.list", { projects, query });
  expect(first.items.filter((item) => item.provider === "github")).toHaveLength(100);
  let cursor = first.next?.github;
  const numbers = new Set(first.items.map((item) => item.number));
  let pages = 1;
  while (cursor) {
    const next = await host.call("inbox.list", { projects, query, cursors: { github: cursor } });
    expect(next.items.every((item) => item.provider === "github")).toBe(true);
    for (const item of next.items) numbers.add(item.number);
    cursor = next.next?.github;
    pages += 1;
    if (!cursor) expect(next.capped?.github).toMatch(/max_inbox_search_results=1000/);
  }
  expect(pages).toBe(10);
  expect(numbers.size).toBe(1_000);
  const refused = await host.call("inbox.list", { projects, query, cursors: { github: "11:0" } });
  expect(refused.errors.github).toBe("Invalid inbox cursor: 11:0");
});
it("a GitHub dot follows its notification thread, not the seen marks, until markRead reads it", async () => {
  const { host, scheduler } = setup("stress");
  const values: InboxSnapshot[] = [];
  host.subscribe("inbox", {}, { snapshot: (value) => values.push(value), event: (value) => values.push(value) });
  scheduler.advance(0);
  const unread = () => values.at(-1)!.items.find((item) => item.notificationId === "9001");
  const item = unread()!;
  expect(item.unseen).toBe(true);
  const key = `github:${item.repo}:${item.kind}:${item.number}`;
  await host.call("inbox.seen.mark", { entries: [{ key, updatedAt: item.updatedAt }] });
  scheduler.advance(0);
  expect(unread()!.unseen).toBe(true);
  await expect(
    host.call("inbox.markRead", { provider: "github", notificationIds: ["../user"] }),
  ).rejects.toMatchObject({ wire: { code: "bad_request" } });
  await expect(
    host.call("inbox.markRead", {
      provider: "github",
      notificationIds: Array.from({ length: 101 }, (_, n) => String(n)),
    }),
  ).rejects.toMatchObject({
    wire: { code: "limit_exceeded", message: expect.stringMatching(/max_inbox_mark_read=100, asked for 101$/) },
  });
  await host.call("inbox.markRead", { provider: "github", notificationIds: ["9001"] });
  scheduler.advance(0);
  expect(unread()).toBeUndefined();
  expect(values.at(-1)!.items.find((row) => row.number === item.number && row.repo === item.repo)).toMatchObject({ unseen: false, unread: false });
});
