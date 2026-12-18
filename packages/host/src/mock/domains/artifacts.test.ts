import { afterEach, expect, it } from "vitest";
import type { ArtifactsRevision } from "@minicode/protocol";
import { createMockHost, createManualScheduler } from "../index";
import { domains } from "../registry";
import type { MockContext, MockDomain } from "../state";
import { createWireValidator } from "../validate.testHelpers";
import { saveArtifact, type ArtifactSave } from "./artifacts";

const capture: MockDomain[] = [];
afterEach(() => { for (const domain of capture.splice(0)) domains.splice(domains.indexOf(domain), 1); });

/** The agents scenario, and its context for the writes an agent's CLI makes. */
async function agents() {
  let ctx!: MockContext;
  const domain: MockDomain = { createSlice: () => ({}), methods: {}, topics: {}, initialize(context) { ctx = context; } };
  domains.push(domain);
  capture.push(domain);
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "agents", scheduler, validate: createWireValidator() });
  await host.call("artifacts.list", { sessionId: "agent-parent" });
  return { host, scheduler, ctx };
}
const save = (fields: Partial<ArtifactSave> = {}): ArtifactSave =>
  ({ id: "notes-1", sessionId: "agent-test-writer", kind: "document", title: "Notes", body: "Body", ...fields });

// Defects: a session's list misses its agents' artifacts, shows another session's, carries bodies, or isn't newest first.
it("lists a session's artifacts with its agents', newest first and without bodies, and reads one by id", async () => {
  const { host } = await agents();
  const listed = await host.call("artifacts.list", { sessionId: "agent-parent" });
  expect(listed.artifacts.map((artifact) => [artifact.id, artifact.sessionId])).toEqual([
    ["refresh-retries-chart", "agent-parent"], ["token-race-report", "agent-token-fixer"],
  ]);
  expect(listed.artifacts.some((artifact) => "body" in artifact)).toBe(false);
  expect((await host.call("artifacts.list", { sessionId: "agent-token-fixer" })).artifacts.map((artifact) => artifact.id)).toEqual(["token-race-report"]);
  expect((await host.call("artifacts.list", { sessionId: "session-rich" })).artifacts).toEqual([]);
  expect(await host.call("artifacts.get", { id: "token-race-report" })).toMatchObject({ kind: "document", body: expect.stringContaining("# Token refresh race") });
  await expect(host.call("artifacts.get", { id: "missing" })).rejects.toMatchObject({ wire: { code: "not_found" } });
});

// Defects: a write leaves the revision where it was, or a rewrite starts the artifact over.
it("moves the revision on every write and keeps an artifact's creation time across a rewrite", async () => {
  const { host, scheduler, ctx } = await agents();
  const revisions: number[] = [];
  const push = (value: ArtifactsRevision) => revisions.push(value.revision);
  host.subscribe("artifacts.revision", {}, { snapshot: push, event: push });
  scheduler.advance(0);
  const first = saveArtifact(ctx, save());
  scheduler.advance(10);
  const second = saveArtifact(ctx, save({ title: "Notes, revised" }));
  scheduler.advance(0);
  expect(revisions).toEqual([0, 1, 2]);
  expect(second).toMatchObject({ title: "Notes, revised", createdAt: first.createdAt });
  // An agent's write reaches its parent's list (the mock clock starts at 0, before the fixtures).
  expect((await host.call("artifacts.list", { sessionId: "agent-parent" })).artifacts.find((artifact) => artifact.id === "notes-1"))
    .toMatchObject({ sessionId: "agent-test-writer", title: "Notes, revised" });
});

// Defects: a write takes over another session's artifact, changes its kind, or passes the CLI's limits.
it("refuses what the daemon refuses, with its reasons and limits", async () => {
  const { ctx } = await agents();
  const refusal = (fields: Partial<ArtifactSave>) => { try { saveArtifact(ctx, save(fields)); } catch (error) { return (error as { wire?: unknown }).wire; } };
  expect(refusal({ id: "token-race-report" })).toMatchObject({ code: "forbidden", reason: "artifact_owner" });
  expect(refusal({ id: "token-race-report", sessionId: "agent-token-fixer", kind: "html" })).toMatchObject({ code: "bad_request", reason: "artifact_kind" });
  expect(refusal({ kind: "unknown" })).toMatchObject({ code: "bad_request", reason: "artifact_kind" });
  expect(refusal({ id: "has space" })).toMatchObject({ code: "bad_request", reason: "artifact_id" });
  expect(refusal({ title: "t".repeat(201) })).toMatchObject({ code: "limit_exceeded", limit: { name: "artifact_title_chars", max: 200, actual: 201 }, message: expect.stringMatching(/artifact_title_chars=200, asked for 201$/) });
  expect(refusal({ body: "b".repeat(240_001) })).toMatchObject({ code: "limit_exceeded", limit: { name: "artifact_body_chars", max: 240_000, actual: 240_001 } });
});
