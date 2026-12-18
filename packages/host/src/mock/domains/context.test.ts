import { expect, it } from "vitest";
import type { McpServers, SkillList } from "@minicode/protocol";
import { createMockHost, createManualScheduler } from "../index";
import { createWireValidator } from "../validate.testHelpers";
import { HOME, WORLD } from "../world";

it("skills reports the backend's 300-entry truncation and refuses an unknown project", () => {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "stress", scheduler, validate: createWireValidator() });
  const lists: SkillList[] = [];
  const sub = host.subscribe("skills", { projectId: WORLD.stress[3]!.id }, { snapshot: list => lists.push(list), event() {} });
  const ends: string[] = [];
  host.subscribe("skills", { projectId: "missing" }, { snapshot() {}, event() {}, end: reason => ends.push(reason) });
  scheduler.advance(0);
  expect(lists[0]!.skills).toHaveLength(300);
  expect(lists[0]!.truncated).toBe(true);
  expect(lists[0]!.maxSkills).toBe(300);
  expect(ends).toEqual(["not_found"]);
  sub.close();
});

function notesHost() {
  return createMockHost({ scenario: "demo", scheduler: createManualScheduler(), validate: createWireValidator() });
}
const noteBase = { title: "Note", body: "body" };

it("a note keeps its source from the first write, and a second note for the same block is refused naming the first", async () => {
  const host = notesHost();
  const first = await host.call("notes.upsert", { note: { ...noteBase, id: "n1", sourceSessionId: "s1", sourceBlockId: "b1" } });
  expect(first).toMatchObject({ sourceSessionId: "s1", sourceBlockId: "b1" });
  const rewritten = await host.call("notes.upsert", { note: { ...noteBase, id: "n1", body: "again", sourceSessionId: "s2", sourceBlockId: "b2" } });
  expect(rewritten).toMatchObject({ body: "again", sourceSessionId: "s1", sourceBlockId: "b1" });
  await expect(host.call("notes.upsert", { note: { ...noteBase, id: "n2", sourceSessionId: "s1", sourceBlockId: "b1" } }))
    .rejects.toMatchObject({ wire: { code: "conflict", reason: "note_source_taken", message: expect.stringContaining("n1") } });
  await host.call("notes.upsert", { note: { ...noteBase, id: "n3", sourceSessionId: "s1", sourceBlockId: "b3" } });
});

// Defect: an untitled note keeps `untitled-<n>` after it gets a real title, or its slug follows
// every save of a half-typed title, or changes again after it was finalized.
it("a final title gives a still-untitled note its slug once, and only when finalizing", async () => {
  const host = notesHost();
  await host.call("notes.upsert", { note: { id: "u1", title: "Untitled", body: "" } });
  expect((await host.call("notes.upsert", { note: { id: "u2", title: "Untitled", body: "" } })).slug).toBe("untitled-2");
  expect((await host.call("notes.upsert", { note: { id: "u2", title: "Trip pl", body: "" } })).slug).toBe("untitled-2");
  expect((await host.call("notes.upsert", { note: { id: "u2", title: "Trip plan", body: "", finalizeSlug: true } })).slug).toBe("trip-plan");
  expect((await host.call("notes.upsert", { note: { id: "u2", title: "Other", body: "", finalizeSlug: true } })).slug).toBe("trip-plan");
  expect((await host.call("notes.upsert", { note: { id: "u1", title: "Untitled", body: "", finalizeSlug: true } })).slug).toBe("untitled");
});

it("a source block id without a session or empty is refused as note_source_incomplete", async () => {
  const host = notesHost();
  await expect(host.call("notes.upsert", { note: { ...noteBase, id: "n1", sourceBlockId: "b1" } })).rejects.toMatchObject({ wire: { code: "bad_request", reason: "note_source_incomplete" } });
  await expect(host.call("notes.upsert", { note: { ...noteBase, id: "n1", sourceSessionId: "s1", sourceBlockId: "" } })).rejects.toMatchObject({ wire: { code: "bad_request", reason: "note_source_incomplete" } });
});

it("note scope is replaced when sent, kept when absent, and a machine note reads back without one", async () => {
  const host = notesHost();
  const [alpha, beta] = [WORLD.demo[0]!.id, WORLD.demo[1]!.id];
  expect((await host.call("notes.upsert", { note: { ...noteBase, id: "n1" } })).scope).toBeUndefined();
  const scoped = await host.call("notes.upsert", { note: { ...noteBase, id: "n1", scope: { kind: "project", projectId: alpha } } });
  expect(scoped.scope).toEqual({ kind: "project", projectId: alpha });
  expect((await host.call("notes.upsert", { note: { ...noteBase, id: "n1", body: "kept" } })).scope).toEqual({ kind: "project", projectId: alpha });
  expect((await host.call("notes.upsert", { note: { ...noteBase, id: "n1", scope: { kind: "project", projectId: beta } } })).scope).toEqual({ kind: "project", projectId: beta });
  const machine = await host.call("notes.upsert", { note: { ...noteBase, id: "n1", scope: { kind: "machine" } } });
  expect("scope" in machine).toBe(false);
  expect("scope" in (await host.call("notes.list", {})).find(note => note.id === "n1")!).toBe(false);
});

it("a project scope with an unknown project is not_found unknown_project, and an unknown scope is bad_request", async () => {
  const host = notesHost();
  await expect(host.call("notes.upsert", { note: { ...noteBase, id: "n1", scope: { kind: "project", projectId: "missing" } } })).rejects.toMatchObject({ wire: { code: "not_found", reason: "unknown_project" } });
  await expect(host.call("notes.upsert", { note: { ...noteBase, id: "n1", scope: { kind: "unknown" } } })).rejects.toMatchObject({ wire: { code: "bad_request", reason: "unknown_note_scope" } });
  expect((await host.call("notes.list", {})).some(note => note.id === "n1")).toBe(false);
});

it("notes.list filters by source session and by project, which keeps the machine's notes", async () => {
  const host = notesHost();
  const [alpha, beta] = [WORLD.demo[0]!.id, WORLD.demo[1]!.id];
  await host.call("notes.upsert", { note: { ...noteBase, id: "machine", sourceSessionId: "s1", sourceBlockId: "b1" } });
  await host.call("notes.upsert", { note: { ...noteBase, id: "alpha", scope: { kind: "project", projectId: alpha }, sourceSessionId: "s1", sourceBlockId: "b2" } });
  await host.call("notes.upsert", { note: { ...noteBase, id: "beta", scope: { kind: "project", projectId: beta } } });
  const ids = async (filter: { sourceSessionId?: string; projectId?: string }) => (await host.call("notes.list", filter)).map(note => note.id).filter(id => ["machine", "alpha", "beta"].includes(id)).sort();
  expect(await ids({})).toEqual(["alpha", "beta", "machine"]);
  expect(await ids({ sourceSessionId: "s1" })).toEqual(["alpha", "machine"]);
  expect(await ids({ projectId: alpha })).toEqual(["alpha", "machine"]);
  expect(await ids({ projectId: beta })).toEqual(["beta", "machine"]);
  expect(await ids({ projectId: beta, sourceSessionId: "s1" })).toEqual(["machine"]);
});

// Daemon parity (`mcp {cwd}`, backend 541159f3). Defects: the topic waits for Claude's listing before
// answering; health never arrives, or arrives unclassified; a failed listing drops the health it had.
it("the mcp topic answers from discovery at once, then pushes Claude's health", async () => {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() });
  const cwd = WORLD.demo[0]!.cwd;
  const values: McpServers[] = [];
  host.subscribe("mcp", { cwd }, { snapshot: value => values.push(value), event: value => values.push(value) });
  scheduler.advance(0);
  expect(values).toHaveLength(2);
  expect(values[0]!.servers.map(server => [server.name, server.health ?? null])).toEqual([["docs", null], ["reference", null], ["issues", null]]);
  expect(values.at(-1)!.servers.find(server => server.name === "docs")!.health).toEqual({ state: "connected", status: "Connected" });
  expect(typeof values.at(-1)!.checkedAt).toBe("number");
});

it("mcp.refresh answers ok at once and pushes a fresh listing", async () => {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() });
  const cwd = WORLD.demo[0]!.cwd;
  const values: McpServers[] = [];
  host.subscribe("mcp", { cwd }, { snapshot: value => values.push(value), event: value => values.push(value) });
  scheduler.advance(0);
  const before = values.length;
  expect(await host.call("mcp.refresh", { cwd })).toEqual({ ok: true });
  expect(values).toHaveLength(before);
  scheduler.advance(0);
  expect(values).toHaveLength(before + 1);
});

it("a failed Claude listing keeps the servers and says why", async () => {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "stress", scheduler, validate: createWireValidator() });
  const values: McpServers[] = [];
  host.subscribe("mcp", { cwd: HOME }, { snapshot: value => values.push(value), event: value => values.push(value) });
  scheduler.advance(0);
  expect(values.at(-1)!.healthError).toBe("Claude MCP status unavailable in the stress scenario");
  expect(values.at(-1)!.servers.length).toBe(values[0]!.servers.length);
});
