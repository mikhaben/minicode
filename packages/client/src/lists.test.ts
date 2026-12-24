import { expect, it, vi } from "vitest";
import type { HostDataSource, SubscriptionHandlers } from "@minicode/host";
import type { HostSessionSummary, TopicName, WatchedSessions } from "@minicode/protocol";
import { createProjectStreams } from "./projects";
import { createIndexes } from "./indexes";
import { createAgentStore } from "./agents";
import { valueKey, withValueCache, type ListCache, type SavedLists, type SavedValue, type ValueCache } from "./caches";
import type { ClientOptions, MachineAccess } from "./types";
import type { RecoveringOptions } from "./subscriptions";

function fixture(listCache?: ListCache, build = () => "build-live") {
  const opened: { topic: TopicName; params: unknown; env: string; config?: RecoveringOptions; handlers: SubscriptionHandlers<TopicName>; close: ReturnType<typeof vi.fn>; restart: ReturnType<typeof vi.fn> }[] = [];
  const options: ClientOptions = {
    host: {} as HostDataSource,
    machines: { status: () => ({ kind: "open", welcome: { build: build() } } as never), subscribeStatus: () => () => {},
      subscribe: (topic, params, handlers, env, config) => {
        const entry = { topic, params, env, config, handlers: handlers as SubscriptionHandlers<TopicName>, close: vi.fn(), restart: vi.fn() };
        opened.push(entry); return { close: entry.close, restart: entry.restart, input() {} };
      } },
    cache: { read: () => undefined, keep() {}, forget() {}, forgetMachine() {} },
    notify: run => { run(); return () => {}; },
    ...(listCache ? { listCache } : {}),
  };
  const projects = createProjectStreams(options);
  return { opened, options, projects, indexes: createIndexes(options, projects), agents: createAgentStore(options) };
}
const row = (id: string, revision = 1, archived = false): HostSessionSummary => ({ id, projectId: "p", revision, status: "idle", createdAt: 1, updatedAt: revision, title: id, cwd: "/repo", harness: "claude", model: "model", runtimeMode: "supervised", archived });

it("shares project streams with an index, keeps unrelated row identity and closes with the last lease", () => {
  const f = fixture();
  const direct = f.projects.acquire("a", "p"), index = f.indexes.acquire("a");
  const projects = f.opened.find(entry => entry.topic === "projects")!;
  projects.handlers.snapshot([{ id: "p", name: "Project", cwd: "/repo" }], "p1");
  expect(f.opened.filter(entry => entry.topic === "sessions.list")).toHaveLength(1);
  const stream = f.opened.find(entry => entry.topic === "sessions.list")!;
  stream.handlers.snapshot([row("one"), row("two")], "c1");
  const first = index.getSnapshot();
  const two = first.rowsByProject.get("p")?.[1];
  expect(first.rowsByProject.get("p")).toBe(direct.getSnapshot().rows);
  stream.handlers.event({ kind: "upsert", session: { ...row("one", 2), title: "Renamed" } }, "c2");
  expect(first.rows[0].title).toBe("one");
  expect(index.getSnapshot().rowsByProject.get("p")).toBe(direct.getSnapshot().rows);
  expect(index.getSnapshot().rows[1]).toBe(two);
  expect(index.getSnapshot().rows[0].title).toBe("Renamed");
  direct.release(); expect(stream.close).not.toHaveBeenCalled();
  index.release(); expect(stream.close).toHaveBeenCalledOnce();
});

it("keeps an archived row authoritative across an unknown event and rejects a late upsert until a snapshot", () => {
  const f = fixture(), lease = f.projects.acquire("a", "p");
  const stream = f.opened[0];
  stream.handlers.snapshot([row("one", 1)], "c1");
  stream.handlers.event({ kind: "upsert", session: row("one", 2, true) }, "c2");
  stream.handlers.event({ kind: "future-event" } as never, "unknown");
  stream.handlers.event({ kind: "upsert", session: row("one", 1, false) }, "late");
  expect(lease.getSnapshot()).toMatchObject({ fresh: false, rows: [row("one", 2, true)] });
  expect(stream.restart).toHaveBeenCalledOnce();
  stream.handlers.snapshot({ kind: "unchanged" }, "c2");
  expect(lease.getSnapshot()).toMatchObject({ fresh: true, rows: [row("one", 2, true)] });
  stream.handlers.event({ kind: "remove", sessionId: "one" }, "c3");
  expect(lease.getSnapshot().rows).toEqual([]);
  lease.release();
});

it("keeps settled children and Operator relations in full watching history, never an active-only list", () => {
  const f = fixture(), lease = f.agents.acquire({ environmentId: "a", sessionId: "parent" });
  const stream = f.opened[0];
  expect(stream.topic).toBe("agents.watching");
  const history: WatchedSessions = { sessions: [
    { sessionId: "child", relation: "child", reports: true, row: { projectId: "p", title: "Finished child", status: "running", needsInput: false, createdAt: 1, parentSessionId: "parent" } },
    { sessionId: "ordinary", relation: "watched", reports: true, row: { projectId: "p", title: "Independent", status: "idle", needsInput: false, createdAt: 2 } },
  ] };
  stream.handlers.snapshot(history, "c1");
  const settled = { sessions: [{ ...history.sessions[0], row: { ...history.sessions[0].row!, status: "idle" as const, latestTurn: { runId: "run", state: "settled" as const } } }, history.sessions[1]] };
  stream.handlers.event(settled, "c2");
  expect(lease.getSnapshot()).toEqual({ kind: "live", value: settled });
  expect(f.opened.map(entry => entry.topic)).toEqual(["agents.watching"]);
  lease.release();
});

it("isolates equal project IDs across machines and ignores disposed source callbacks", () => {
  const f = fixture(), a = f.projects.acquire("a", "p"), b = f.projects.acquire("b", "p");
  const [listA, listB] = f.opened.filter(entry => entry.topic === "sessions.list");
  listA!.handlers.snapshot([row("from-a")], "a1");
  listB!.handlers.snapshot([row("from-b")], "b1");
  expect(a.getSnapshot().rows[0].id).toBe("from-a");
  expect(b.getSnapshot().rows[0].id).toBe("from-b");
  const notified = vi.fn(); a.subscribe(notified);
  f.projects.dispose();
  listA!.handlers.event({ kind: "remove", sessionId: "from-a" }, "late");
  expect(notified).not.toHaveBeenCalled();
});

it("does not clear a failed project catalog when an existing project's rows update", () => {
  const f = fixture(), index = f.indexes.acquire("a");
  const catalog = f.opened[0];
  catalog.handlers.snapshot([{ id: "p", name: "Project", cwd: "/repo" }], "p1");
  const stream = f.opened.find(entry => entry.topic === "sessions.list")!;
  stream.handlers.snapshot([row("one")], "c1");
  catalog.handlers.end?.("failed");
  expect(index.getSnapshot().error).toEqual({ list: "projects", reason: "failed" });
  stream.handlers.event({ kind: "upsert", session: row("one", 2) }, "c2");
  expect(index.getSnapshot().error).toEqual({ list: "projects", reason: "failed" });
  index.release();
});

it("publishes no failure while a catalog, list or pins stream waits for its machine (Defect: environment_offline published as a failure though the stream resumes by itself)", () => {
  const f = fixture(), index = f.indexes.acquire("a");
  const catalog = f.opened[0]!;
  catalog.handlers.snapshot([{ id: "p", name: "Project", cwd: "/repo" }], "p1");
  const list = f.opened.find(entry => entry.topic === "sessions.list")!, pins = f.opened.find(entry => entry.topic === "pins")!;
  list.handlers.snapshot([row("one")], "c1");
  for (const stream of [catalog, list, pins]) stream.handlers.end?.("environment_offline");
  expect(index.getSnapshot()).toMatchObject({ loaded: true, rows: [{ id: "one" }] });
  expect(index.getSnapshot().error).toBeUndefined();
  expect(index.getSnapshot().freshProjects.size).toBe(0);
  index.release();
});

it("retries a machine's ended catalog and lists and leaves the open ones alone (Defects: Retry leaving an ended catalog or list ended, or opening a second copy of an open one)", () => {
  const f = fixture(), index = f.indexes.acquire("a");
  const catalog = f.opened[0]!;
  catalog.handlers.snapshot([{ id: "p", name: "Project", cwd: "/repo" }, { id: "q", name: "Other", cwd: "/other" }], "p1");
  const lists = f.opened.filter(entry => entry.topic === "sessions.list");
  lists[0]!.handlers.end?.("failed");
  catalog.handlers.end?.("shutdown");
  expect(index.getSnapshot().error).toEqual({ list: "projects", reason: "shutdown" });
  const opened = f.opened.length;
  f.indexes.retry("a");
  expect(f.opened.slice(opened).map(entry => [entry.topic, (entry.params as { projectId?: string }).projectId])).toEqual([["projects", undefined], ["sessions.list", "p"], ["pins", "p"]]);
  f.opened.at(-3)!.handlers.snapshot([{ id: "p", name: "Project", cwd: "/repo" }, { id: "q", name: "Other", cwd: "/other" }], "p2");
  f.opened.at(-2)!.handlers.snapshot([row("one")], "c2");
  expect(index.getSnapshot().error).toBeUndefined();
  index.release();
});

// Backend D320, K7. Defects: rows ignore the project's pins, an unpin leaves the pin shown, a pin
// change gives unchanged rows new objects so every row repaints, a child's mascot attribute never
// reaches its row, or a failed pins stream goes unnoticed.
it("reopens a pins stream the machine ended when the list is acquired again, and clears its failure on the next pins (Defects: Retry never reopening pins, or the pins failure outliving its fresh pins)", () => {
  const f = fixture(), lease = f.projects.acquire("a", "p");
  f.opened.find(entry => entry.topic === "sessions.list")!.handlers.snapshot([row("one")], "c1");
  f.opened.find(entry => entry.topic === "pins")!.handlers.end?.("failed");
  expect(lease.getSnapshot().error).toEqual({ list: "pins", reason: "failed" });
  const opened = f.opened.length;
  f.projects.acquire("a", "p").release();
  expect(f.opened.slice(opened).map(entry => entry.topic)).toEqual(["pins"]);
  f.opened.at(-1)!.handlers.snapshot({ projectId: "p", sessionIds: ["one"] }, "p2");
  expect(lease.getSnapshot().error).toBeUndefined();
  expect(lease.getSnapshot().rows[0]).toMatchObject({ id: "one", pinned: true });
  lease.release();
});

it("marks the rows the project's pins list, resolves mascots and keeps unchanged rows the same object", () => {
  const f = fixture(), lease = f.projects.acquire("a", "p");
  const list = f.opened.find(entry => entry.topic === "sessions.list")!;
  const pins = f.opened.find(entry => entry.topic === "pins")!;
  expect(pins.params).toEqual({ projectId: "p" });
  list.handlers.snapshot([row("one"), { ...row("two"), attributes: { "module:agents": { mascot: "frog" } } }], "c1");
  pins.handlers.snapshot({ projectId: "p", sessionIds: ["one"] }, "p1");
  const [one, two] = lease.getSnapshot().rows;
  expect(one).toMatchObject({ id: "one", pinned: true });
  expect(two).toMatchObject({ id: "two", mascot: "frog" });
  expect(two!.pinned).toBeUndefined();
  pins.handlers.event({ projectId: "p", sessionIds: [] }, "p2");
  expect(lease.getSnapshot().rows[0]!.pinned).toBeUndefined();
  expect(lease.getSnapshot().rows[1]).toBe(two);
  pins.handlers.end?.("failed");
  expect(lease.getSnapshot()).toMatchObject({ error: { list: "pins", reason: "failed" }, rows: [{ id: "one" }, { id: "two" }] });
  lease.release();
});

function memoryCache(initial: Record<string, SavedLists> = {}) {
  const held = new Map(Object.entries(initial));
  const writes: [string, SavedLists][] = [];
  const cache: ListCache = { read: env => held.get(env), write(env, lists) { held.set(env, lists); writes.push([env, lists]); }, forget(env) { held.delete(env); } };
  return { cache, writes };
}
const savedProject = { id: "p", name: "Project", cwd: "/repo" }, otherProject = { id: "q", name: "Other", cwd: "/other" };
const saved = (build = "build-live"): SavedLists => ({
  savedAt: 1, projects: [savedProject, otherProject],
  lists: { p: { summaries: [row("one"), row("two")], cursor: "saved-cursor", pinned: ["one"], build }, q: { summaries: [], pinned: [], build } },
});

it("starts a cold index from the saved projects, rows and pins, none fresh, and resumes each list from its saved cursor", () => {
  const f = fixture(memoryCache({ a: saved() }).cache), index = f.indexes.acquire("a");
  expect(index.getSnapshot()).toMatchObject({ projects: [savedProject, otherProject], loaded: false });
  expect(index.getSnapshot().freshProjects.size).toBe(0);
  expect(index.getSnapshot().rows.map(item => [item.id, item.pinned])).toEqual([["one", true], ["two", undefined]]);
  const list = f.opened.find(entry => entry.topic === "sessions.list" && (entry.params as { projectId: string }).projectId === "p")!;
  expect(list.params).toEqual({ projectId: "p", acceptUnchanged: true });
  expect(list.config).toMatchObject({ first: true, cursor: "saved-cursor" });
  index.release();
});

it("takes an unchanged answer as fresh without a write, then saves a changed list with its cursor, pins and the welcome's build", () => {
  const memory = memoryCache({ a: saved() }), f = fixture(memory.cache), index = f.indexes.acquire("a");
  const list = f.opened.find(entry => entry.topic === "sessions.list" && (entry.params as { projectId: string }).projectId === "p")!;
  const pins = f.opened.find(entry => entry.topic === "pins" && (entry.params as { projectId: string }).projectId === "p")!;
  f.opened.find(entry => entry.topic === "projects")!.handlers.snapshot([savedProject, otherProject], "projects-1");
  list.handlers.snapshot({ kind: "unchanged" }, "saved-cursor");
  pins.handlers.snapshot({ projectId: "p", sessionIds: ["one"] }, "pins-1");
  expect(index.getSnapshot().freshProjects.has("p")).toBe(true);
  expect(memory.writes).toEqual([]);
  list.handlers.event({ kind: "upsert", session: { ...row("two", 2), title: "Renamed" } }, "cursor-2");
  expect(memory.writes).toHaveLength(1);
  expect(memory.writes[0]![1]).toMatchObject({ lists: { p: { build: "build-live", cursor: "cursor-2", pinned: ["one"], summaries: [{ id: "one" }, { id: "two", title: "Renamed" }] } } });
  index.release();
});

it("saves pins only onto a list that is fresh, never onto saved rows still waiting for the machine", () => {
  const memory = memoryCache({ a: saved() }), f = fixture(memory.cache), lease = f.projects.acquire("a", "p");
  const pins = f.opened.find(entry => entry.topic === "pins")!;
  pins.handlers.snapshot({ projectId: "p", sessionIds: ["two"] }, "pins-1");
  expect(memory.writes).toEqual([]);
  f.opened.find(entry => entry.topic === "sessions.list")!.handlers.snapshot([row("one"), row("two")], "fresh-cursor");
  expect(memory.writes.at(-1)![1].lists.p).toMatchObject({ cursor: "fresh-cursor", pinned: ["two"] });
  lease.release();
});

it("drops a project the machine no longer lists from the saved lists", () => {
  const memory = memoryCache({ a: saved() }), f = fixture(memory.cache), index = f.indexes.acquire("a");
  f.opened.find(entry => entry.topic === "projects")!.handlers.snapshot([savedProject], "projects-1");
  expect(memory.writes).toHaveLength(1);
  expect(memory.writes[0]![1].projects).toEqual([savedProject]);
  expect(Object.keys(memory.writes[0]![1].lists)).toEqual(["p"]);
  index.release();
});

const savedBy = (summaries: HostSessionSummary[], build: string): ListCache => ({
  read: () => ({ savedAt: 1, projects: [{ id: "p", name: "p", cwd: "/repo" }], lists: { p: { summaries, cursor: "saved", pinned: [], build } } }),
  write() {}, forget() {},
});

it("replaces a cached row when a new daemon build adds its armed reset at the same revision", () => {
  const cached = row("scheduled");
  const f = fixture(savedBy([cached], "build-old")), lease = f.projects.acquire("a", "p");
  const stream = f.opened.find(entry => entry.topic === "sessions.list")!;
  const at = Date.UTC(2026, 11, 3, 14, 20);
  stream.handlers.snapshot([{ ...cached, scheduledResumeAt: at }], "armed");
  expect(lease.getSnapshot().rows[0]?.scheduledResumeAt).toBe(at);
  stream.handlers.event({ kind: "upsert", session: { ...cached, revision: cached.revision + 1 } }, "cleared");
  expect(lease.getSnapshot().rows[0]?.scheduledResumeAt).toBeUndefined();
  lease.release();
});

it("a reopened list names every row it holds, live-event rows included, so a row deleted while away goes, and the changed answer makes the list fresh", () => {
  const f = fixture(), lease = f.projects.acquire("a", "p");
  const stream = f.opened.find(entry => entry.topic === "sessions.list")!;
  stream.handlers.snapshot([row("one"), row("two")], "c1");
  stream.handlers.event({ kind: "upsert", session: row("live") }, "c2");
  stream.handlers.end?.("environment_offline");
  expect(lease.getSnapshot().fresh).toBe(false);
  expect(stream.config?.paramsOnOpen?.()).toEqual({ projectId: "p", acceptUnchanged: true, known: [{ id: "one", revision: 1 }, { id: "two", revision: 1 }, { id: "live", revision: 1 }] });
  stream.handlers.snapshot({ kind: "changed", sessions: [row("two", 2), row("new", 1)], removed: ["live"] }, "c3");
  expect(lease.getSnapshot()).toMatchObject({ fresh: true });
  expect(lease.getSnapshot().rows.map(item => [item.id, item.revision])).toEqual([["one", 1], ["two", 2], ["new", 1]]);
  expect(stream.config?.paramsOnOpen?.()).toMatchObject({ known: [{ id: "one", revision: 1 }, { id: "two", revision: 2 }, { id: "new", revision: 1 }] });
  lease.release();
});

it("known goes only to the build that served the rows: saved rows of another build reopen with the cursor alone until this build serves them", () => {
  const other = fixture(savedBy([row("old")], "build-old")), lease = other.projects.acquire("a", "p");
  const stream = other.opened.find(entry => entry.topic === "sessions.list")!;
  expect(stream.config).toMatchObject({ cursor: "saved" });
  expect(stream.config?.paramsOnOpen?.()).toEqual({ projectId: "p", acceptUnchanged: true });
  stream.handlers.snapshot({ kind: "unchanged" }, "c1");
  expect(lease.getSnapshot().fresh).toBe(true);
  expect(stream.config?.paramsOnOpen?.()).toEqual({ projectId: "p", acceptUnchanged: true, known: [{ id: "old", revision: 1 }] });
  lease.release();
  const same = fixture(savedBy([row("kept", 3)], "build-live")), kept = same.projects.acquire("a", "p");
  expect(same.opened.find(entry => entry.topic === "sessions.list")!.config?.paramsOnOpen?.()).toMatchObject({ known: [{ id: "kept", revision: 3 }] });
  kept.release();
});

it("each saved list keeps the build that served its rows, so after a daemon update a list the new build has not answered reopens without known", () => {
  const memory = memoryCache();
  let build = "build-1";
  const listOf = (f: ReturnType<typeof fixture>, projectId: string) => f.opened.filter(entry => entry.topic === "sessions.list" && (entry.params as { projectId: string }).projectId === projectId).at(-1)!;
  const first = fixture(memory.cache, () => build), index = first.indexes.acquire("a");
  first.opened.find(entry => entry.topic === "projects")!.handlers.snapshot([savedProject, otherProject], "projects-1");
  listOf(first, "p").handlers.snapshot([row("one")], "p1");
  listOf(first, "q").handlers.snapshot([{ ...row("other"), projectId: "q" }], "q1");
  build = "build-2";
  listOf(first, "p").handlers.snapshot([row("one", 2)], "p2");
  index.release();
  const relaunched = fixture(memory.cache, () => build), again = relaunched.indexes.acquire("a");
  expect(listOf(relaunched, "q").config?.paramsOnOpen?.()).toEqual({ projectId: "q", acceptUnchanged: true });
  expect(listOf(relaunched, "p").config?.paramsOnOpen?.()).toEqual({ projectId: "p", acceptUnchanged: true, known: [{ id: "one", revision: 2 }] });
  again.release();
});

it("a list another build saved is saved under the build that answers it unchanged", () => {
  const memory = memoryCache({ a: saved("build-saved") }), f = fixture(memory.cache), lease = f.projects.acquire("a", "p");
  f.opened.find(entry => entry.topic === "sessions.list")!.handlers.snapshot({ kind: "unchanged" }, "saved-cursor");
  expect(memory.writes.at(-1)![1].lists.p).toMatchObject({ build: "build-live", summaries: [{ id: "one" }, { id: "two" }] });
  lease.release();
});

function valueWorld(initial: Record<string, SavedValue<unknown>> = {}) {
  const held = new Map(Object.entries(initial));
  const cache: ValueCache = { read: <T>(_env: string, key: string) => held.get(key) as SavedValue<T> | undefined, write(_env, key, value) { held.set(key, value); }, forget() {}, retainProjects() {} };
  const opened: { config?: RecoveringOptions; handlers: SubscriptionHandlers<TopicName>; restart: ReturnType<typeof vi.fn> }[] = [];
  const plain: MachineAccess = { status: () => ({ kind: "open", welcome: { build: "b" } } as never), subscribeStatus: () => () => {},
    subscribe: (_topic, _params, handlers, _env, config) => { const entry = { config, handlers: handlers as SubscriptionHandlers<TopicName>, restart: vi.fn() }; opened.push(entry); return { close() {}, restart: entry.restart, input() {} }; } };
  const reads: { have?: string; resolve(answer: unknown): void }[] = [];
  const read = ((_method: string, _params: unknown, options?: { have?: string }) => new Promise(resolve => { reads.push({ ...(options?.have === undefined ? {} : { have: options.have }), resolve }); })) as HostDataSource["read"];
  return { held, opened, reads, access: withValueCache(plain, read, cache) };
}
const settingsKey = valueKey("settings", {}), describeKey = valueKey("backend.describe", {});

it("a cached value topic offers its saved digest, and an unchanged answer hands the saved value back as a fresh snapshot", () => {
  const w = valueWorld({ [settingsKey]: { value: { theme: "saved" }, digest: "d1", savedAt: 1 } });
  const seen: unknown[] = [];
  w.access.subscribeCached("settings", {}, { saved: value => seen.push(["saved", value]), snapshot: (value, cursor) => seen.push(["snapshot", value, cursor]), event() {} } as never, "a");
  const [subscription] = w.opened;
  expect(subscription!.config).toEqual({ have: "d1" });
  subscription!.handlers.unchanged!("c1", "d1");
  expect(seen).toEqual([["saved", { theme: "saved" }], ["snapshot", { theme: "saved" }, "c1"]]);
  subscription!.handlers.snapshot({ theme: "new" } as never, "c2", "d2");
  expect(w.held.get(settingsKey)).toMatchObject({ value: { theme: "new" }, digest: "d2" });
  subscription!.handlers.unchanged!("c3", "not-held");
  expect(subscription!.restart).toHaveBeenCalledOnce();
  expect(seen).toHaveLength(3);
});

it("a read's unchanged answer applies only to the digest still saved: one that names an older digest reads the value again instead of pairing it with a newer one", async () => {
  const w = valueWorld({ [describeKey]: { value: { name: "v1" }, digest: "d1", savedAt: 1 } });
  const kept = w.access.callCached("backend.describe", {}, "a", () => {});
  w.reads[0]!.resolve({ unchanged: true, digest: "d1" });
  expect(await kept).toEqual({ name: "v1" });
  const first = w.access.callCached("backend.describe", {}, "a", () => {}), second = w.access.callCached("backend.describe", {}, "a", () => {});
  expect(w.reads.slice(1).map(answer => answer.have)).toEqual(["d1", "d1"]);
  w.reads[2]!.resolve({ unchanged: false, value: { name: "v2" }, digest: "d2" });
  expect(await second).toEqual({ name: "v2" });
  w.reads[1]!.resolve({ unchanged: true, digest: "d1" });
  await vi.waitFor(() => expect(w.reads).toHaveLength(4));
  expect(w.reads[3]!.have).toBe("");
  expect(w.held.get(describeKey)).toMatchObject({ value: { name: "v2" }, digest: "d2" });
  w.reads[3]!.resolve({ unchanged: false, value: { name: "v3" }, digest: "d3" });
  expect(await first).toEqual({ name: "v3" });
  expect(w.held.get(describeKey)).toMatchObject({ value: { name: "v3" }, digest: "d3" });
});

it("subscribes active projects newest-first at priority 1 and archived projects at priority 3", () => {
  const older = { id: "old", name: "Old", cwd: "/old" };
  const newer = { id: "new", name: "New", cwd: "/new" };
  const archived = { id: "arch", name: "Archived", cwd: "/arch", archived: true };
  const memory = memoryCache({
    a: {
      savedAt: 1,
      projects: [older, archived, newer],
      lists: {
        old: { summaries: [{ ...row("s-old", 1), projectId: "old", updatedAt: 100 }], pinned: [] },
        new: { summaries: [{ ...row("s-new", 1), projectId: "new", updatedAt: 500 }], pinned: [] },
      },
    },
  });
  const f = fixture(memory.cache);
  const index = f.indexes.acquire("a");
  const lists = f.opened.filter(entry => entry.topic === "sessions.list");
  expect(lists.map(entry => [(entry.params as { projectId: string }).projectId, entry.config?.priority])).toEqual([
    ["new", 1],
    ["old", 1],
    ["arch", 3],
  ]);
  const pins = f.opened.filter(entry => entry.topic === "pins");
  expect(pins.map(entry => [(entry.params as { projectId: string }).projectId, entry.config?.priority])).toEqual([
    ["new", 1],
    ["old", 1],
    ["arch", 3],
  ]);
  const projectsSub = f.opened.find(entry => entry.topic === "projects")!;
  expect(projectsSub.config?.rank?.()).toBeGreaterThan(lists[0]!.config?.rank?.() ?? 0);
  expect(lists[0]!.config?.rank?.()).toBeGreaterThan(lists[1]!.config?.rank?.() ?? 0);
  expect(lists[1]!.config?.rank?.()).toBeGreaterThan(pins[0]!.config?.rank?.() ?? 0);
  expect(pins[0]!.config?.rank?.()).toBeGreaterThan(pins[1]!.config?.rank?.() ?? 0);
  index.release();
});

it("persists projectsDigest and pinsDigest in ListCache, sends them as have, and handles unchanged answers", () => {
  const memory = memoryCache();
  const first = fixture(memory.cache);
  const firstIndex = first.indexes.acquire("a");
  const firstProjects = first.opened.find(entry => entry.topic === "projects")!;
  expect(firstProjects.config?.have).toBe("");
  firstProjects.handlers.snapshot([savedProject], "p1", "proj-d1");
  const firstList = first.opened.find(entry => entry.topic === "sessions.list")!;
  const firstPins = first.opened.find(entry => entry.topic === "pins")!;
  expect(firstPins.config?.have).toBe("");
  firstList.handlers.snapshot([row("one")], "l1");
  firstPins.handlers.snapshot({ projectId: "p", sessionIds: ["one"] }, "pins-1", "pins-d1");
  expect(memory.cache.read("a")).toMatchObject({ projectsDigest: "proj-d1", lists: { p: { pinsDigest: "pins-d1" } } });
  firstIndex.release();

  const writesBefore = memory.writes.length;
  const relaunched = fixture(memory.cache);
  const secondIndex = relaunched.indexes.acquire("a");
  const secondProjects = relaunched.opened.find(entry => entry.topic === "projects")!;
  const secondPins = relaunched.opened.find(entry => entry.topic === "pins")!;
  expect(secondProjects.config?.have).toBe("proj-d1");
  expect(secondPins.config?.have).toBe("pins-d1");
  secondProjects.handlers.unchanged?.("p2", "proj-d1");
  secondPins.handlers.unchanged?.("pins-2", "pins-d1");
  expect(secondIndex.getSnapshot().loaded).toBe(true);
  expect(memory.writes).toHaveLength(writesBefore);
  secondProjects.handlers.unchanged?.("p3", "wrong-digest");
  expect(secondProjects.restart).toHaveBeenCalledOnce();
  secondIndex.release();
});

it("replaces a cached row when openAsk changes at the same revision on an array snapshot", () => {
  const f = fixture(), lease = f.projects.acquire("a", "p");
  const stream = f.opened.find(entry => entry.topic === "sessions.list")!;
  stream.handlers.snapshot([row("ask", 1)], "c1");
  expect(lease.getSnapshot().rows[0]?.openAsk).toBeUndefined();
  stream.handlers.snapshot([{ ...row("ask", 1), openAsk: { kind: "question", title: "Ship now?" } }], "c2");
  expect(lease.getSnapshot().rows[0]?.openAsk).toEqual({ kind: "question", title: "Ship now?" });
  stream.handlers.snapshot([{ ...row("ask", 1), openAsk: { kind: "question", title: "Changed title" } }], "c3");
  expect(lease.getSnapshot().rows[0]?.openAsk).toEqual({ kind: "question", title: "Changed title" });
  stream.handlers.snapshot([row("ask", 1)], "c4");
  expect(lease.getSnapshot().rows[0]?.openAsk).toBeUndefined();
  lease.release();
});
