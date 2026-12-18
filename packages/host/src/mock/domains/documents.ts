import type { ClientDocument } from "@minicode/protocol";
import { limitError } from "../../errors";
import * as demo from "../fixtures/demo/documents";
import * as empty from "../fixtures/empty/documents";
import * as stress from "../fixtures/stress/documents";
import { longProjectWorkspace, workspaceFixture } from "../sessionFixtures";
import { localWorld, remoteWorld } from "../worldDescriptor";
import type { MockContext, MockDomain } from "../state";
declare module "../state" { interface MockSlices { documents: Map<string, ClientDocument> } }
const fixtures = { demo, empty, stress, agents: demo };
// crates/core/runtime/src/backend/documents.rs:26, 200-218; docs/protocol.md:433.
const CLIENT_DOCUMENT_BYTES = 2_000_000;
function get(ctx: MockContext, key: string): ClientDocument { return structuredClone(ctx.slice("documents").get(key) ?? { key, value: null }); }
function objectValue(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === "object" && !Array.isArray(value);
}
function notAnObject(ctx: MockContext, key: string): never {
  return ctx.fail("bad_request", "not_an_object", `client document ${key} must be a JSON object`);
}
function set(ctx: MockContext, key: string, value: unknown, ifAbsent = false): ClientDocument {
  if (key.startsWith("workspace.snapshot.v") && !objectValue(value)) notAnObject(ctx, key);
  const bytes = new TextEncoder().encode(JSON.stringify(value)).length;
  if (bytes > CLIENT_DOCUMENT_BYTES) throw limitError("client_document_bytes", CLIENT_DOCUMENT_BYTES, bytes, "the client document is too large to save;");
  if (ifAbsent && ctx.slice("documents").has(key)) return get(ctx, key);
  const document = { key, value: structuredClone(value), updatedAt: ctx.scheduler.now() };
  ctx.slice("documents").set(key, document);
  ctx.publish("client.document", (params) => params.key === key, { kind: "event", data: document, cursor: "" });
  return structuredClone(document);
}
export const documentsDomain = {
  createSlice: (scenario, workspace, world = localWorld(scenario)) => {
    const fixture = fixtures[scenario];
    const named = fixture.namedWorkspaces as Record<string, ClientDocument>;
    if (workspace !== undefined && workspace !== "default" && workspace !== "remote-session" && !Object.prototype.hasOwnProperty.call(named, workspace)) throw new Error(`Unknown workspace ${workspace}`);
    const value = workspace === "long-project" ? longProjectWorkspace(world) : workspaceFixture(scenario, workspace, workspace === "remote-session" ? remoteWorld(scenario) : world);
    if (workspace === "remote-session" && value && typeof value === "object") {
      const snapshot = value as { projectCwd: string; sessions: { id: string; cwd: string; backend?: unknown }[]; tabs: { layout: { id: string }; focusedId: string }[] };
      snapshot.projectCwd = `remote://mock-remote/${snapshot.projectCwd.slice(1)}`;
      for (const session of snapshot.sessions) { session.id = "remote-shell"; session.cwd = snapshot.projectCwd; delete session.backend; }
      for (const tab of snapshot.tabs) { tab.layout.id = "remote-shell"; tab.focusedId = "remote-shell"; }
    }
    const remote = remoteWorld(scenario), project = remote.projects[0];
    const key = project ? `remote://${remote.environmentId}/${project.cwd.slice(1)}` : "";
    return { documents: new Map<string, ClientDocument>([
      ["workspace.snapshot.v1", { key: "workspace.snapshot.v1", value, updatedAt: fixture.workspace.updatedAt }],
      ["connections.remote.v1", { key: "connections.remote.v1", value: { ...(project ? { [`projects:${key}`]: { key, environmentId: remote.environmentId, projectId: project.id, cwd: project.cwd } } : {}), ...(workspace === "remote-session" ? { "tabs:remote-shell": "session-rich" } : {}) } }],
    ]) };
  },
  methods: {
    "client.document.get": (ctx, { key }) => get(ctx, key),
    "client.document.set": (ctx, { key, value, ifAbsent }) => set(ctx, key, value, ifAbsent),
    "client.document.update": (ctx, { key, entry, value }) => {
      const current = get(ctx, key);
      if (!objectValue(current.value) && !(current.value === null && current.updatedAt === undefined)) notAnObject(ctx, key);
      const next: Record<string, unknown> = objectValue(current.value) ? { ...current.value } : {};
      if (value === null) delete next[entry]; else Object.defineProperty(next, entry, { value, enumerable: true, configurable: true, writable: true });
      return set(ctx, key, next);
    },
  }, topics: {
    "client.document": (ctx, { key }, sink) => { sink.snapshot(get(ctx, key), ""); return { close() {} }; },
  },
} satisfies MockDomain;
