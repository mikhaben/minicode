import { expect, it, vi } from "vitest";
import { HostError, type HostDataSource } from "@minicode/host";
import { METHOD_ATTRS } from "@minicode/protocol";
import { CLIENT_WRITES, createCommandRunner } from "./commands";
import { createRouter } from "@minicode/host/router";
import { createManualScheduler, createMockHost } from "@minicode/host/mock";
import type { MachineAccess } from "./types";

const machines = { status: () => ({ kind: "connecting" }), subscribeStatus: () => () => {}, subscribe: vi.fn() } as unknown as MachineAccess;
it("retries equal command IDs on their original distinct machines with frozen payloads", async () => {
  const calls: { env?: string; commandId?: string; text: string }[] = [];
  const call = vi.fn(async (_method, params, options) => {
    calls.push({ env: options.env, commandId: options.commandId, text: params.text });
    if (calls.filter(item => item.env === options.env).length === 1) throw new HostError("reply lost", { kind: "disconnected", uncertain: true });
    return { sessionId: params.sessionId, revision: 2 };
  });
  const runner = createCommandRunner({ host: { call } as unknown as HostDataSource, machines });
  const a = { sessionId: "same", text: "A" }, b = { sessionId: "same", text: "B" };
  expect((await runner.execute("a:send:same", "a", "sessions.send", a, { commandId: "equal" })).kind).toBe("uncertain");
  expect((await runner.execute("b:send:same", "b", "sessions.send", b, { commandId: "equal" })).kind).toBe("uncertain");
  a.text = "Changed"; b.text = "Changed";
  await runner.retry("a:send:same"); await runner.retry("b:send:same");
  expect(calls).toEqual([{ env: "a", commandId: "equal", text: "A" }, { env: "b", commandId: "equal", text: "B" }, { env: "a", commandId: "equal", text: "A" }, { env: "b", commandId: "equal", text: "B" }]);
});
it("does not dispatch another unresolved action or silently use a new command ID", async () => {
  let answer!: (value: unknown) => void;
  const call = vi.fn(() => new Promise(resolve => { answer = resolve; }));
  const runner = createCommandRunner({ host: { call } as unknown as HostDataSource, machines });
  const first = runner.execute("a:send:s", "a", "sessions.send", { sessionId: "s", text: "First" }, { commandId: "original" });
  expect(await runner.execute("a:send:s", "a", "sessions.send", { sessionId: "s", text: "Second" }, { commandId: "new" })).toEqual({ kind: "pending", commandId: "original" });
  expect(call).toHaveBeenCalledOnce(); answer({ sessionId: "s", revision: 1 });
  expect((await first).kind).toBe("accepted");
});
it("cannot publish a disposed source's late receipt or retry it through another source", async () => {
  let answer!: (value: unknown) => void;
  const call = vi.fn(() => new Promise(resolve => { answer = resolve; }));
  const runner = createCommandRunner({ host: { call } as unknown as HostDataSource, machines });
  const notify = vi.fn(); runner.subscribe(notify);
  const first = runner.execute("a:send:s", "a", "sessions.send", { sessionId: "s", text: "Old" });
  runner.dispose(); notify.mockClear(); const snapshot = runner.getSnapshot();
  answer({ sessionId: "s", revision: 1 }); await first;
  expect(runner.getSnapshot()).toBe(snapshot); expect(notify).not.toHaveBeenCalled();
  await expect(runner.retry("a:send:s")).rejects.toThrow(); expect(call).toHaveBeenCalledOnce();
});
it("admits only the union's protocol commands, including worktree, Undo and draft", async () => {
  expect(CLIENT_WRITES).toEqual(expect.arrayContaining(["sessions.selectWorktree", "sessions.undoSend", "sessions.draft"]));
  expect(CLIENT_WRITES.every(method => METHOD_ATTRS[method].command)).toBe(true);
  const call = vi.fn(); const runner = createCommandRunner({ host: { call } as unknown as HostDataSource, machines });
  expect((await runner.execute("read", "a", "projects.list" as never, {} as never)).kind).toBe("refused");
  expect(call).not.toHaveBeenCalled();
});

it.each([
  ["sessions.nativeAgents.stop", { sessionId: "owner", agentId: "native", executionId: "execution" }],
  ["sessions.nativeAgents.message", { sessionId: "owner", agentId: "native", executionId: "execution", intent: "steer", text: "Focus on tests" }],
  ["sessions.nativeAgents.approve", { sessionId: "owner", agentId: "native", executionId: "execution", requestId: "approval", decision: "allow" }],
  ["sessions.nativeAgents.answer", { sessionId: "owner", agentId: "native", executionId: "execution", requestId: "question", reply: { kind: "skipped" } }],
] as const)("admits %s and retries only its captured native execution, machine and operation ID", async (method, params) => {
  const call = vi.fn().mockRejectedValueOnce(new HostError("Lost receipt", { uncertain: true })).mockResolvedValue({ commandId: "native-operation", sessionId: "owner", revision: 2 });
  const runner = createCommandRunner({ host: { call } as unknown as HostDataSource, machines });
  expect((await runner.execute("native-action", "peer", method, params, { commandId: "native-operation" })).kind).toBe("uncertain");
  expect(call).toHaveBeenCalledOnce();
  expect((await runner.retry("native-action")).kind).toBe("accepted");
  expect(call.mock.calls).toEqual([
    [method, params, { commandId: "native-operation", env: "peer" }],
    [method, params, { commandId: "native-operation", env: "peer" }],
  ]);
  runner.dispose();
});
it("keeps an uncertain peer command unknown while its peer is absent and confirms it on the re-paired peer", async () => {
  const scheduler = createManualScheduler();
  const primary = createMockHost({ scenario: "empty", scheduler, environmentId: "local" });
  const old = createMockHost({ scenario: "demo", scheduler, environmentId: "same" }), replacement = createMockHost({ scenario: "demo", scheduler, environmentId: "same" });
  scheduler.advance(0);
  const router = createRouter({ primary, primaryFallback: "peers", peerOffline: "queue" }); router.addPeer("same", old);
  vi.spyOn(old, "call").mockRejectedValue(new HostError("Lost receipt", { kind: "disconnected", uncertain: true }));
  const toPrimary = vi.spyOn(primary, "call");
  const runner = createCommandRunner({ host: router, machines });
  const params = { projectId: "project-minicode", sessionId: "session-rich", title: "Captured title" };
  try {
    expect((await runner.execute("same:update", "same", "sessions.update", params, { commandId: "one-id" })).kind).toBe("uncertain");
    router.removePeer("same");
    expect((await runner.retry("same:update")).kind).toBe("uncertain");
    router.addPeer("same", replacement);
    const resent = vi.spyOn(replacement, "call");
    expect((await runner.retry("same:update")).kind).toBe("accepted");
    expect(resent.mock.calls).toEqual([["sessions.update", params, { commandId: "one-id", env: "same" }]]);
    expect(toPrimary.mock.calls.filter(([method]) => method === "sessions.update")).toEqual([]);
  } finally { router.removePeer("same"); }
});
