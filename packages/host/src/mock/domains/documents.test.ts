import { expect, it } from "vitest";
import { createManualScheduler, createMockHost } from "../index";
import { createWireValidator } from "../validate.testHelpers";

function setup() {
  return createMockHost({ scenario: "empty", scheduler: createManualScheduler(), validate: createWireValidator() });
}
it("stages a projectless unbound draft beside the demo catalog without creating a session", async () => {
  const host = createMockHost({ scenario: "demo", workspace: "home-draft", scheduler: createManualScheduler(), validate: createWireValidator() });
  const snapshot = (await host.call("client.document.get", { key: "workspace.snapshot.v1" })).value;
  expect(snapshot).toMatchObject({ projectCwd: "~", activeTabId: "deck-home-draft", projectTerminals: [] });
  expect(snapshot).toHaveProperty("tabs.length", 2);
  expect(snapshot).toHaveProperty("sessions.1", { id: "home-draft", cwd: "~", harness: "claude", model: "claude:opus-5-5", modelSettings: {}, runtimeMode: "supervised", title: "New session" });
  expect(snapshot).not.toHaveProperty("sessions.1.backend");
  expect(await host.call("projects.list", {})).not.toHaveLength(0);
});
it("updates individual document entries without losing another writer, and deletes rather than storing null", async () => {
  const host = setup();
  await host.call("client.document.update", { key: "remote.tabs", entry: "a", value: { title: "A" } });
  await host.call("client.document.update", { key: "remote.tabs", entry: "b", value: { title: "B" } });
  expect((await host.call("client.document.update", { key: "remote.tabs", entry: "a", value: null })).value).toEqual({ b: { title: "B" } });
  const read = await host.call("client.document.get", { key: "remote.tabs" });
  (read.value as Record<string, unknown>).b = "mutated";
  expect((await host.call("client.document.get", { key: "remote.tabs" })).value).toEqual({ b: { title: "B" } });
});
it("isolates older clients' writes and entry updates from a newer document", async () => {
  const host = setup();
  const older = { call: host.call.bind(host) };
  const newer = { call: host.call.bind(host) };
  await newer.call("client.document.set", { key: "connections.remote.v2", value: { "tabs:new": "session-new", future: { setting: true } } });
  const before = JSON.stringify(await newer.call("client.document.get", { key: "connections.remote.v2" }));
  await older.call("client.document.set", { key: "connections.remote.v1", value: {} });
  await older.call("client.document.update", { key: "connections.remote.v1", entry: "tabs:old", value: "session-old" });
  expect(JSON.stringify(await newer.call("client.document.get", { key: "connections.remote.v2" }))).toBe(before);
  expect((await older.call("client.document.get", { key: "connections.remote.v1" })).value).toEqual({ "tabs:old": "session-old" });
});
it("conditionally creates an absent document without replacing or publishing an existing null document", async () => {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "empty", scheduler, validate: createWireValidator() });
  const events: unknown[] = [];
  const subscription = host.subscribe("client.document", { key: "conditional.v1" }, { snapshot() {}, event: value => events.push(value) });
  scheduler.advance(0);
  const original = await host.call("client.document.set", { key: "conditional.v1", value: null, ifAbsent: true });
  scheduler.advance(1);
  expect(events).toEqual([original]);
  expect(await host.call("client.document.set", { key: "conditional.v1", value: { replacement: true }, ifAbsent: true })).toEqual(original);
  scheduler.advance(0);
  expect(events).toEqual([original]);
  expect(await host.call("client.document.get", { key: "conditional.v1" })).toEqual(original);
  subscription.close();
});
it("refuses non-object workspaces and updates to stored non-objects without erasing them", async () => {
  const host = setup();
  await expect(host.call("client.document.set", { key: "workspace.snapshot.v1", value: [] })).rejects.toMatchObject({ wire: { code: "bad_request", reason: "not_an_object" } });
  await host.call("client.document.set", { key: "workspace.snapshot.v2", value: { future: true } });
  await expect(host.call("client.document.set", { key: "workspace.snapshot.v2", value: [] })).rejects.toMatchObject({ wire: { reason: "not_an_object" } });
  expect((await host.call("client.document.get", { key: "workspace.snapshot.v2" })).value).toEqual({ future: true });
  await host.call("client.document.set", { key: "sessions.inFlight.v1", value: [] });
  await expect(host.call("client.document.update", { key: "sessions.inFlight.v1", entry: "a", value: true })).rejects.toMatchObject({ wire: { code: "bad_request", reason: "not_an_object" } });
  expect((await host.call("client.document.get", { key: "sessions.inFlight.v1" })).value).toEqual([]);
  await host.call("client.document.set", { key: "null", value: null });
  await expect(host.call("client.document.update", { key: "null", entry: "a", value: true })).rejects.toMatchObject({ wire: { reason: "not_an_object" } });
});
it("measures serialized UTF-8 bytes for every key and keeps the prior document after refused set or update", async () => {
  const host = setup();
  const value = { text: "x".repeat(1_999_989) };
  await host.call("client.document.set", { key: "workspace.snapshot.v1", value });
  await expect(host.call("client.document.update", { key: "workspace.snapshot.v1", entry: "x", value: true })).rejects.toMatchObject({ wire: { code: "limit_exceeded", limit: { name: "client_document_bytes", max: 2_000_000, actual: 2_000_009 } } });
  expect((await host.call("client.document.get", { key: "workspace.snapshot.v1" })).value).toEqual(value);
  await host.call("client.document.set", { key: "other", value: {} });
  await expect(host.call("client.document.set", { key: "other", value: { text: "é".repeat(1_000_000) } })).rejects.toThrow("client_document_bytes=2000000, asked for 2000011");
  expect((await host.call("client.document.get", { key: "other" })).value).toEqual({});
});
