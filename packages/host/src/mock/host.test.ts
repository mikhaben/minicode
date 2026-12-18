import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { METHOD_ATTRS, TOPIC_ATTRS } from "@minicode/protocol";
import type { MethodName, TopicName } from "@minicode/protocol";
import { createMockHost } from "./host";
import { createManualScheduler } from "./scheduler";
import { createWireValidator } from "./validate.testHelpers";
import { domains } from "./registry";
import type { MockContext, MockDomain, TopicSink } from "./state";
import { parseScenario } from "./scenario";
import { HostError } from "../errors";
import { WORLD } from "./world";

let domain: MockDomain;
let calls: number;
beforeEach(() => {
  calls = 0;
  domain = {
    createSlice: () => ({}),
    topics: {},
    methods: {
      "sessions.send": (_ctx, params, call) => {
        calls++;
        return { commandId: call.commandId!, sessionId: params.sessionId, revision: calls };
      },
    },
  };
  domains.push(domain);
});
afterEach(() => { domains.pop(); vi.useRealTimers(); });
function setup() {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() });
  return { host, scheduler };
}
it("keeps structural validation while handlers report annotated limits", async () => {
  const { host } = setup();
  await expect(host.call("files.stat", { paths: "wrong" } as never)).rejects.toMatchObject({ wire: { code: "bad_request" } });
});

it("boots the long project in its long-branch worktree with real project sessions", async () => {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "stress", scheduler, workspace: "long-project" });
  const project = WORLD.stress.find(project => project.id === "project-long")!;
  const document = await host.call("client.document.get", { key: "workspace.snapshot.v1" });
  expect(document.value).toMatchObject({ projectCwd: project.cwd, sessions: [expect.objectContaining({ cwd: project.worktrees![1].path, backend: { projectId: project.id, sessionId: "session-long-worktree" } })] });
  let rows: unknown = [];
  const subscription = host.subscribe("sessions.list", { projectId: project.id }, { snapshot: value => { rows = value; }, event() {} });
  scheduler.advance(0);
  expect(rows).toHaveLength(2);
  subscription.close();
});

const send = { sessionId: "session-1", text: "Hello" };
const command = { commandId: "command-1" };

it("a source built over the mock that replaces call answers reads through that call, so its fake still sees cached reads", async () => {
  const { host } = setup();
  const seen: string[] = [];
  const fake = Object.assign(Object.create(host) as typeof host, {
    call: ((method, params, options) => { seen.push(method); return host.call(method, params, options); }) as typeof host.call,
  });
  await fake.read("projects.list", {}, { have: "d1" });
  expect(seen).toEqual(["projects.list"]);
});
it("mock subscription end preserves the wire limit", () => {
  const error = { code: "limit_exceeded" as const, message: "Overflow", retryable: false, uncertain: false,
    limit: { name: "subscriber_bytes", max: 8_388_608, actual: 8_388_609 } };
  domain.topics["machines"] = (_ctx, _params, sink) => { sink.end("limit_exceeded", undefined, error); return { close() {} }; };
  const { host, scheduler } = setup(); const received: unknown[] = [];
  host.subscribe("machines", {}, { snapshot() {}, event() {}, error: error => received.push(error), end: reason => received.push(reason) });
  scheduler.advance(0); expect(received).toEqual([error, "limit_exceeded"]);
});

it("forgets definite refusals but replays successful and uncertain outcomes", async () => {
  let busy = true;
  domain.methods["sessions.send"] = (ctx, params, call) => {
    calls++;
    if (busy) ctx.fail("busy", "session_running", "Running");
    return { commandId: call.commandId!, sessionId: params.sessionId, revision: 1 };
  };
  const { host } = setup();
  await expect(host.call("sessions.send", send, command)).rejects.toMatchObject({ wire: { code: "busy" } });
  busy = false;
  await expect(host.call("sessions.send", send, command)).resolves.toMatchObject({ revision: 1 });
  await host.call("sessions.send", send, command);
  expect(calls).toBe(2);
  domain.methods["sessions.send"] = () => { calls++; throw new HostError("May have run", { uncertain: true }); };
  const uncertain = createMockHost({ scenario: "demo", scheduler: createManualScheduler() });
  await expect(uncertain.call("sessions.send", send, command)).rejects.toMatchObject({ uncertain: true });
  expect(uncertain.outbox).toMatchObject([{ commandId: command.commandId, state: "uncertain" }]);
  await expect(uncertain.retry(command.commandId)).rejects.toMatchObject({ uncertain: true });
  expect(calls).toBe(3);
});

it("retry reconciles the seeded uncertain command without another turn", async () => {
  delete domain.methods["sessions.send"];
  const host = createMockHost({ scenario: "stress", scheduler: createManualScheduler() });
  const changed = vi.fn(); host.onOutbox(changed);
  expect(host.outbox).toMatchObject([{ commandId: "uncertain-demo" }]);
  await host.retry("uncertain-demo");
  expect(host.outbox).toEqual([]);
  expect(changed).toHaveBeenCalledOnce();
});

it("concurrent Retry clicks do not discard another uncertain command", async () => {
  domain.methods["sessions.send"] = () => { throw new HostError("May have run", { uncertain: true }); };
  const host = createMockHost({ scenario: "stress", scheduler: createManualScheduler() });
  await expect(host.call("sessions.send", send, { commandId: "another" })).rejects.toMatchObject({ uncertain: true });
  const changed = vi.fn(); host.onOutbox(changed);
  await Promise.all([host.retry("uncertain-demo"), host.retry("uncertain-demo")]);
  expect(host.outbox).toMatchObject([{ commandId: "another" }]);
  expect(changed).toHaveBeenCalledOnce();
});

describe("mock dispatch protects the UI's command state", () => {
  it("opens on the next tick and advertises socket-only methods too", () => {
    const { host, scheduler } = setup();
    expect(host.status.kind).toBe("connecting");
    scheduler.advance(0);
    expect(host.status.kind).toBe("open");
    if (host.status.kind !== "open") throw new Error("expected welcome");
    expect(host.status.welcome.methods).toEqual(Object.keys(METHOD_ATTRS).sort());
    expect(host.status.welcome.topics).toEqual(Object.keys(TOPIC_ATTRS).sort());
    expect(createWireValidator()("#/$defs/Welcome", host.status.welcome)).toBeNull();
  });
  it("a retry with equal reordered params replays the original receipt without a second turn", async () => {
    const { host } = setup();
    const first = await host.call("sessions.send", send, command);
    expect(await host.call("sessions.send", { text: "Hello", sessionId: "session-1" }, command)).toEqual(first);
    expect(calls).toBe(1);
    expect(first.commandId).toBe("command-1");
  });
  it("a command id cannot silently send an edited message", async () => {
    const { host } = setup();
    await host.call("sessions.send", send, command);
    await expect(host.call("sessions.send", { ...send, text: "Different" }, command)).rejects.toMatchObject({ wire: { code: "conflict", reason: "command_signature_mismatch" } });
    expect(calls).toBe(1);
  });
  it("concurrent retries share one in-flight effect, and missing ids get generated", async () => {
    const { host } = setup();
    const receipts = await Promise.all([host.call("sessions.send", send, command), host.call("sessions.send", send, command)]);
    expect(receipts[0]).toEqual(receipts[1]);
    expect(calls).toBe(1);
    expect((await host.call("sessions.send", send)).commandId).toMatch(/^[0-9a-f-]{36}$/);
    expect(calls).toBe(2);
  });
  it("abort releases the UI immediately while the admitted effect remains replayable", async () => {
    let finish!: () => void;
    const effect = new Promise<void>((resolve) => { finish = resolve; });
    domain.methods["sessions.send"] = async (_ctx, params, call) => {
      calls++;
      await effect;
      return { commandId: call.commandId!, sessionId: params.sessionId, revision: 1 };
    };
    const { host } = setup();
    const controller = new AbortController();
    const pending = host.call("sessions.send", send, { ...command, signal: controller.signal });
    await Promise.resolve();
    controller.abort();
    await expect(pending).rejects.toMatchObject({ wire: { code: "cancelled" } });
    finish();
    expect(await host.call("sessions.send", send, command)).toEqual({ commandId: "command-1", sessionId: "session-1", revision: 1 });
    expect(calls).toBe(1);
  });
  it("an already-aborted turn never starts", async () => {
    const { host } = setup();
    await expect(host.call("sessions.send", send, { signal: AbortSignal.abort() })).rejects.toMatchObject({ wire: { code: "cancelled" } });
    expect(calls).toBe(0);
  });
  it("unmigrated calls visibly fail instead of inventing success", async () => {
    domain.methods["notes.list"] = undefined;
    const { host } = setup();
    await expect(host.call("notes.list", {})).rejects.toMatchObject({ wire: { code: "unsupported", reason: "mock_unimplemented", message: "mock host has no handler for notes.list" } });
  });
  it("socket-only methods cannot run in a webview", async () => {
    const { host } = setup();
    await expect(host.call("ssh.askpass", { token: "token", prompt: "Password", confirm: false })).rejects.toMatchObject({ wire: { code: "forbidden", reason: "socket_only" } });
  });
  it("unknown methods fail only that call", async () => {
    const { host } = setup();
    await expect(host.call("missing.method" as MethodName, {})).rejects.toMatchObject({ wire: { code: "not_found", reason: "unknown_method" } });
    expect((await host.call("backend.describe", {})).homeDir).toBe("/Users/demo");
  });
  it("invalid params report the schema path before starting a turn", async () => {
    const { host } = setup();
    await expect(host.call("sessions.send", { sessionId: 42, text: "Hello" } as never)).rejects.toMatchObject({ wire: { code: "bad_request", message: expect.stringContaining("/sessionId") } });
    expect(calls).toBe(0);
  });
  it("a remote environment cannot leak local data", async () => {
    const { host } = setup();
    await expect(host.call("backend.describe", {}, { env: "remote" })).rejects.toMatchObject({ wire: { code: "not_found", reason: "unknown_environment" } });
    expect((await host.call("backend.describe", {}, { env: "mock-local" })).environmentId).toBe("mock-local");
  });
  it("local-only refusal precedes unknown environment lookup", async () => {
    const { host } = setup();
    const method = Object.keys(METHOD_ATTRS).find((name) => METHOD_ATTRS[name as MethodName].webview && !METHOD_ATTRS[name as MethodName].remote) as MethodName;
    await expect(host.call(method, {}, { env: "remote" })).rejects.toMatchObject({ wire: { code: "forbidden", reason: "local_only" } });
  });
  it("unknown retries do not lose an uncertain command silently", async () => {
    const { host } = setup();
    await expect(host.retry("unknown")).rejects.toMatchObject({ wire: { code: "not_found" } });
    expect(host.outbox).toEqual([]);
  });
});


it("streams a remote turn through the real session domain without changing the local conversation", async () => {
  delete domain.methods["sessions.send"];
  const { host, scheduler } = setup();
  const local: unknown[] = [], remote: unknown[] = [];
  host.subscribe("session", { sessionId: "session-rich" }, { snapshot: value => local.push(value), event: value => local.push(value) });
  host.subscribe("session", { sessionId: "session-rich" }, { snapshot: value => remote.push(value), event: value => remote.push(value) }, { env: "mock-remote" });
  scheduler.advance(0); local.length = 0; remote.length = 0;
  await host.call("sessions.send", { sessionId: "session-rich", text: "Review the gateway" }, { env: "mock-remote", commandId: "remote-turn" });
  scheduler.advance(360);
  expect(local).toEqual([]);
  expect(remote.length).toBeGreaterThan(1);
  expect(JSON.stringify(remote)).toContain("Review the gateway");
  const updated = vi.fn();
  host.subscribe("session", { sessionId: "session-rich" }, { snapshot: updated, event() {} }, { env: "mock-remote" });
  scheduler.advance(0);
  expect(updated.mock.calls[0][0]).toMatchObject({ kind: "snapshot", value: { status: "running", session: { cwd: "/home/demo/src/api-gateway" } } });
});

it.each(["é".repeat(4096) + "a", "secret\r", "secret\n", "secret\0"])("recalls a refused SSH answer without leaking it into the receipt (%#)", async answer => {
  vi.useFakeTimers();
  let ctx!: MockContext;
  domain.methods["backend.describe"] = context => { ctx = context; return context.slice("backend").description; };
  const { host, scheduler } = setup(); await host.call("backend.describe", {});
  const contexts: import("../types").ClientRequestContext[] = [];
  host.onClientRequest("ssh.prompt", async (_params, context) => {
    contexts.push(context); return { answer: context.refused ? "é".repeat(4096) : answer };
  });
  const pending = ctx.requestClient("ssh.prompt", { jobId: "limits", kind: "password", text: "Password" });
  scheduler.advance(0); await vi.runAllTimersAsync();
  scheduler.advance(0);
  expect(await pending).toEqual({ answer: "é".repeat(4096) });
  expect(contexts).toHaveLength(2);
  expect(contexts[1].requestId).toBe(contexts[0].requestId);
  expect(contexts[1].refused).toMatchObject(answer.length > 4096
    ? { code: "limit_exceeded", message: expect.stringContaining("ssh_answer_bytes=8192, asked for 8193"), limit: { name: "ssh_answer_bytes", max: 8192, actual: 8193 } }
    : { code: "bad_request", reason: "invalid_answer" });
});

it("restores a remote shell without hydrating a colliding local session id", async () => {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "demo", workspace: "remote-session", scheduler, validate: createWireValidator() });
  const workspace = (await host.call("client.document.get", { key: "workspace.snapshot.v1" })).value as { sessions: { id: string; cwd: string; backend?: unknown }[] };
  expect(workspace.sessions[0]).toMatchObject({ id: "remote-shell", cwd: "remote://mock-remote/home/demo/src/api-gateway" });
  expect(workspace.sessions[0].backend).toBeUndefined();
  expect((await host.call("client.document.get", { key: "connections.remote.v1" })).value).toMatchObject({ "tabs:remote-shell": "session-rich" });
});

describe("SSH setup uses client requests and isolated machine environments", () => {
  async function authenticate(host: ReturnType<typeof createMockHost>, scheduler: ReturnType<typeof createManualScheduler>) {
    host.onClientRequest("ssh.prompt", async () => ({ answer: "test-password" }));
    // Let admission reach the prompt, then deliver its scheduled request.
    await Promise.resolve(); await Promise.resolve();
    scheduler.advance(0);
  }
  it("saves only after authentication and makes the new remote world readable", async () => {
    const { host, scheduler } = setup();
    const pending = host.call("ssh.setup.run", { jobId: "job-new", target: "demo@new-host", name: "New gateway", port: 2222 });
    await authenticate(host, scheduler);
    const result = await pending;
    const description = await host.call("machines.describe", { id: result.machineId });
    expect(description.machine.ssh).toEqual({ target: "demo@new-host", port: 2222 });
    expect(description.machine.name).toBe("New gateway");
    expect((await host.call("projects.list", {}, { env: description.machine.environmentId }))[0]!.cwd).toBe("/home/demo/src/api-gateway");
  });
  it("cancels a pending setup without saving a machine or leaving a prompt for late handlers", async () => {
    const { host, scheduler } = setup();
    const controller = new AbortController();
    const pending = host.call("ssh.setup.run", { jobId: "job-cancel", target: "demo@cancel" }, { signal: controller.signal });
    const rejected = expect(pending).rejects.toMatchObject({ wire: { code: "cancelled" } });
    await Promise.resolve(); await Promise.resolve();
    controller.abort(); await rejected;
    await Promise.resolve();
    const prompt = vi.fn();
    host.onClientRequest("ssh.prompt", prompt); scheduler.advance(0);
    expect(prompt).not.toHaveBeenCalled();
    const snapshot = vi.fn();
    host.subscribe("machines", {}, { snapshot, event() {} }); scheduler.advance(0);
    expect(snapshot.mock.calls[0]![0]).toHaveLength(1);
  });
  it("keeps an old build connected while work prevents its update", async () => {
    domain.initialize = ctx => { if (!ctx.env) ctx.slice("machines").rows[0]!.build = "older"; };
    const { host, scheduler } = setup();
    const pending = host.call("machines.update", { id: "machine-gateway", jobId: "job-update" });
    await authenticate(host, scheduler);
    expect(await pending).toEqual({ machineId: "machine-gateway", outcome: "update_pending" });
    expect((await host.call("machines.describe", { id: "machine-gateway" })).machine.build).toBe("older");
    const snapshot = vi.fn();
    host.subscribe("ssh.setup", { jobId: "job-update" }, { snapshot, event() {} }); scheduler.advance(0);
    expect(snapshot.mock.calls[0]![0]).toMatchObject({ phase: "done", outcome: "update_pending", error: { code: "busy" } });
  });
  it("preserves the protocol mismatch outcome when the RPC is refused", async () => {
    domain.initialize = ctx => { if (!ctx.env) ctx.slice("machines").rows[0]!.protocol = 999; };
    const { host, scheduler } = setup();
    const pending = host.call("machines.update", { id: "machine-gateway", jobId: "job-mismatch" });
    const rejected = expect(pending).rejects.toMatchObject({ wire: { reason: "protocol_mismatch" } });
    await authenticate(host, scheduler); await rejected;
    const snapshot = vi.fn();
    host.subscribe("ssh.setup", { jobId: "job-mismatch" }, { snapshot, event() {} }); scheduler.advance(0);
    expect(snapshot.mock.calls[0]![0]).toMatchObject({ phase: "failed", outcome: "protocol_mismatch", error: { reason: "protocol_mismatch" } });
  });
});

it("remote sessions upserts never reach local subscribers, even with the same session id", async () => {
  const { host, scheduler } = setup(), local = vi.fn(), remote = vi.fn();
  host.subscribe("sessions.list", { projectId: "project-minicode" }, { snapshot() {}, event: local });
  host.subscribe("sessions.list", { projectId: "project-remote-gateway" }, { snapshot() {}, event: remote }, { env: "mock-remote" });
  scheduler.advance(0);
  await host.call("sessions.update", { projectId: "project-remote-gateway", sessionId: "session-rich", title: "Gateway review" }, { env: "mock-remote" });
  scheduler.advance(0);
  expect(local).not.toHaveBeenCalled();
  expect(remote).toHaveBeenCalledWith(expect.objectContaining({ kind: "upsert", session: expect.objectContaining({ title: "Gateway review", cwd: "/home/demo/src/api-gateway" }) }), expect.any(String));
  expect((await host.call("projects.list", {}))[0].cwd).toContain("/Users/demo");
  expect((await host.call("projects.list", {}, { env: "mock-remote" }))[0].cwd).toBe("/home/demo/src/api-gateway");
  expect((await host.call("files.readText", { path: "/home/demo/src/api-gateway/README.md" }, { env: "mock-remote" })).content).toContain("api-gateway");
  await expect(host.call("files.readText", { path: "/home/demo/src/api-gateway/README.md" })).rejects.toMatchObject({ wire: { code: "not_found" } });
});

it("offline environment calls refuse and subscriptions end; disconnecting an online machine ends its streams", async () => {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: "stress", scheduler, validate: createWireValidator() }), offline = vi.fn(), online = vi.fn();
  host.subscribe("sessions.list", { projectId: "project-remote-gateway" }, { snapshot() {}, event() {}, end: offline }, { env: "mock-offline" });
  host.subscribe("sessions.list", { projectId: "project-remote-gateway" }, { snapshot() {}, event() {}, end: online }, { env: "mock-remote" });
  scheduler.advance(0);
  expect(offline).toHaveBeenCalledWith("environment_offline", undefined);
  await expect(host.call("projects.list", {}, { env: "mock-offline" })).rejects.toMatchObject({ wire: { code: "unavailable", reason: "environment_offline" } });
  await expect(host.call("machines.describe", { id: "machine-offline" })).rejects.toMatchObject({ wire: { reason: "machine_offline" } });
  await expect(host.call("machines.remove", { id: "machine-gateway" })).rejects.toMatchObject({ wire: { code: "forbidden", reason: "socket_only" } });
  await host.call("machines.disconnect", { id: "machine-gateway" }); scheduler.advance(0);
  expect(online).toHaveBeenCalledWith("environment_offline", undefined);
  await expect(host.call("projects.list", {}, { env: "mock-remote" })).rejects.toMatchObject({ wire: { reason: "environment_offline" } });
});

it("every environment initializes once, and lifecycle transitions run on the scheduler without adding wire states", async () => {
  const initialized: (string | undefined)[] = [];
  domain.initialize = ctx => { initialized.push(ctx.env); };
  const { host, scheduler } = setup(); scheduler.advance(0);
  expect(initialized.sort()).toEqual(["mock-remote", undefined].sort());
  host.simulateReconnect(); scheduler.advance(0);
  expect(initialized).toHaveLength(2);
  const stopped = host.lifecycle.stop();
  expect(await host.lifecycle.status()).toEqual({ state: "starting" });
  scheduler.advance(0); await stopped;
  expect(await host.lifecycle.status()).toEqual({ state: "stopped" });
  const started = host.lifecycle.start(); scheduler.advance(0); await started;
  expect(await host.lifecycle.status()).toEqual({ state: "running" });
  const restarted = host.lifecycle.restart(); scheduler.advance(0); await restarted;
  expect(await host.lifecycle.status()).toEqual({ state: "running" });
  let wireState: string | undefined;
  host.subscribe("backend.status", {}, { snapshot: value => { wireState = value.state; }, event() {} }); scheduler.advance(0);
  expect(wireState).toBe("running");
});
describe("mock subscriptions protect live views", () => {
  it("delivers a deferred snapshot followed by ordered events, then exactly one final end", () => {
    let sink!: TopicSink<"backend.status">;
    domain.topics["backend.status"] = (ctx, _params, target) => {
      sink = target;
      target.snapshot(ctx.slice("backend").status, "initial");
      target.event({ ...ctx.slice("backend").status, updateReserved: true }, "next");
      return { close() {} };
    };
    const { host, scheduler } = setup();
    const items: string[] = [];
    const subscription = host.subscribe("backend.status", {}, {
      snapshot: (_data, cursor) => items.push(cursor),
      event: (_data, cursor) => items.push(cursor),
      end: (reason) => items.push(reason),
    });
    expect(items).toEqual([]);
    scheduler.advance(0);
    expect(items).toEqual(["initial", "next"]);
    subscription.close();
    subscription.close();
    sink.event({} as never, "after-close");
    scheduler.advance(0);
    expect(items).toEqual(["initial", "next", "unsubscribed"]);
  });
  it("reconnect and explicit restart replace snapshots without ending the view", () => {
    const { host, scheduler } = setup();
    const snapshot = vi.fn();
    const end = vi.fn();
    const subscription = host.subscribe("backend.status", {}, { snapshot, event() {}, end });
    scheduler.advance(0);
    host.simulateReconnect();
    scheduler.advance(0);
    subscription.restart();
    scheduler.advance(0);
    expect(snapshot).toHaveBeenCalledTimes(3);
    expect(end).not.toHaveBeenCalled();
  });
  it("overflow resumes from the last cursor; gap and restart discard it", () => {
    const cursors: (string | undefined)[] = [];
    let sink!: TopicSink<"backend.status">;
    domain.topics["backend.status"] = (ctx, _params, target, options) => {
      sink = target;
      cursors.push(options.cursor);
      target.snapshot(ctx.slice("backend").status, "latest");
      return { close() {} };
    };
    const { host, scheduler } = setup();
    const end = vi.fn();
    const subscription = host.subscribe("backend.status", {}, { snapshot() {}, event() {}, end }, { cursor: "resume" });
    scheduler.advance(0);
    sink.end("overflow");
    scheduler.advance(0);
    sink.end("gap");
    scheduler.advance(0);
    subscription.restart();
    scheduler.advance(0);
    expect(cursors).toEqual(["resume", "latest", undefined, undefined]);
    expect(end).not.toHaveBeenCalled();
  });
  it("a close before the first tick drops queued snapshots", () => {
    const { host, scheduler } = setup();
    const snapshot = vi.fn();
    const end = vi.fn();
    host.subscribe("backend.status", {}, { snapshot, event() {}, end }).close();
    scheduler.advance(0);
    expect(snapshot).not.toHaveBeenCalled();
    expect(end).toHaveBeenCalledExactlyOnceWith("unsubscribed", undefined);
  });
  it("a renderer restart cannot resurrect a source that has already ended", () => {
    let opens = 0;
    domain.topics["backend.status"] = (ctx, _params, sink) => {
      opens++;
      sink.snapshot(ctx.slice("backend").status, "final");
      sink.end("shutdown");
      return { close() {} };
    };
    const { host, scheduler } = setup();
    const items: string[] = [];
    const subscription = host.subscribe("backend.status", {}, {
      snapshot: () => { items.push("snapshot"); if (opens === 1) subscription.restart(); },
      event() {},
      end: (reason) => items.push(reason),
    });
    scheduler.advance(0);
    expect(opens).toBe(1);
    expect(items).toEqual(["snapshot", "shutdown"]);
  });
  it("unknown topics and remote worlds end without a local snapshot", () => {
    const { host, scheduler } = setup();
    const snapshot = vi.fn();
    const end = vi.fn();
    host.subscribe("no.topic" as TopicName, {}, { snapshot, event() {}, end });
    host.subscribe("backend.status", {}, { snapshot, event() {}, end }, { env: "remote" });
    scheduler.advance(0);
    expect(snapshot).not.toHaveBeenCalled();
    expect(end.mock.calls.map(([reason]) => reason)).toEqual(["not_found", "not_found"]);
  });
  it("schema validation rejects malformed dynamic topic output", () => {
    domain.topics["backend.status"] = (_ctx, _params, sink) => {
      sink.snapshot({ state: "invalid" } as never, "0");
      return { close() {} };
    };
    const { host, scheduler } = setup();
    host.subscribe("backend.status", {}, { snapshot() {}, event() {} });
    expect(() => scheduler.advance(0)).toThrow("backend.status snapshot at");
  });
  it("context publication reaches only the matching subscription and stays deferred", async () => {
    let context!: MockContext;
    domain.methods["backend.describe"] = (ctx) => { context = ctx; return ctx.slice("backend").description; };
    const { host, scheduler } = setup();
    const event = vi.fn();
    host.subscribe("backend.status", {}, { snapshot() {}, event });
    host.subscribe("backend.status", {}, { snapshot() {}, event }, { env: "remote" });
    scheduler.advance(0);
    await host.call("backend.describe", {});
    context.publish("backend.status", () => true, { kind: "event", data: { ...context.slice("backend").status, updateReserved: true }, cursor: "1" });
    expect(event).not.toHaveBeenCalled();
    scheduler.advance(0);
    expect(event).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ updateReserved: true }), "1");
  });
});

describe("client requests keep refusal and expiry visible", () => {
  it("pending prompts reach a handler registered later, and invalid answers retry the same request", async () => {
    vi.useFakeTimers();
    let context!: MockContext;
    domain.methods["backend.describe"] = (ctx) => { context = ctx; return ctx.slice("backend").description; };
    const { host, scheduler } = setup();
    await host.call("backend.describe", {});
    const pending = context.requestClient("ssh.prompt", { jobId: "job", kind: "hostKey", text: "Trust host?" });
    const contexts: unknown[] = [];
    host.onClientRequest("ssh.prompt", async (_params, context) => {
      contexts.push(context);
      return { answer: context.refused ? "yes" : "maybe" };
    });
    scheduler.advance(0);
    // Finish the promise continuations of the first answer before ticking the manual scheduler.
    await vi.runAllTimersAsync();
    expect(contexts).toHaveLength(1);
    scheduler.advance(0);
    await expect(pending).resolves.toEqual({ answer: "yes" });
    expect(contexts[1]).toMatchObject({ requestId: (contexts[0] as { requestId: string }).requestId, expiresAt: 120000, refused: { code: "bad_request", reason: "invalid_answer" } });
  });
  it("expired prompts are dropped without calling a late handler", async () => {
    let context!: MockContext;
    domain.methods["backend.describe"] = (ctx) => { context = ctx; return ctx.slice("backend").description; };
    const { host, scheduler } = setup();
    await host.call("backend.describe", {});
    const pending = context.requestClient("ssh.prompt", { jobId: "job", kind: "password", text: "Password" });
    const rejection = expect(pending).rejects.toMatchObject({ wire: { code: "interaction_required" } });
    scheduler.advance(120000);
    await rejection;
    const handler = vi.fn();
    host.onClientRequest("ssh.prompt", handler);
    scheduler.advance(0);
    expect(handler).not.toHaveBeenCalled();
  });
});

it("unknown scenario names name their supported replacements", () => {
  expect(parseScenario(null)).toBe("demo");
  expect(() => parseScenario("x")).toThrow('unknown scenario "x"; expected one of demo, empty, stress, agents');
});
