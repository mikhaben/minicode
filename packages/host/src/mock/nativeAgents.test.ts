import { expect, it } from "vitest";
import type { HostSession, SessionSync } from "@minicode/protocol";
import { createMockHost, createManualScheduler } from "./index";
import { createWireValidator } from "./validate.testHelpers";

function fixture() {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "agents", scheduler, validate: createWireValidator() });
  const sessionId = "native-agent-parent";
  const updates: SessionSync[] = [];
  host.subscribe("session", { sessionId }, { snapshot: value => updates.push(value), event: value => updates.push(value) });
  scheduler.advance(0);
  const read = () => {
    let value: HostSession | undefined;
    const subscription = host.subscribe("session", { sessionId }, { snapshot: sync => { if (sync.kind === "snapshot") value = sync.value; }, event() {} });
    scheduler.advance(0);
    subscription.close();
    return value!;
  };
  return { host, scheduler, sessionId, read, updates };
}

it("stops only the named native execution and never the idle owner's session or another child", async () => {
  const { host, scheduler, sessionId, read, updates } = fixture();
  const params = { sessionId, agentId: "native-stop", executionId: "exec-stop" };
  const receipt = await host.call("sessions.nativeAgents.stop", params, { commandId: "stop-one" });
  scheduler.advance(0);
  const requested = updates.flatMap(sync => sync.kind === "delta" ? sync.value.session?.nativeAgents ?? [] : []).filter(agent => agent.lastOperation?.admission === "requested");
  expect(requested.find(agent => agent.id === params.agentId)).toMatchObject({ execution: { state: "running" }, lastOperation: { admission: "requested", operationId: "stop-one" } });
  const after = await read();
  expect(after.status).toBe("idle");
  expect(after.session.nativeAgents!.find(agent => agent.id === params.agentId)).toMatchObject({ execution: { state: "stopped", stoppedBy: { kind: "user" } }, lastOperation: { admission: "accepted" } });
  expect(after.session.nativeAgents!.find(agent => agent.id === "native-steer")?.execution?.state).toBe("running");
  expect(await host.call("sessions.nativeAgents.stop", params, { commandId: "stop-one" })).toEqual(receipt);
  await expect(host.call("sessions.nativeAgents.stop", params)).rejects.toMatchObject({ wire: { code: "conflict", reason: "native_stale" } });
});

it("does not turn stale start or steer into another intent, and accepts the declared profiles", async () => {
  const { host, scheduler, sessionId, read } = fixture();
  await host.call("sessions.nativeAgents.message", { sessionId, agentId: "native-steer", executionId: "exec-steer", intent: "steer", text: "Focus on tests" });
  scheduler.advance(0);
  expect((await read()).session.nativeAgents!.find(agent => agent.id === "native-steer")?.lastOperation?.action).toBe("steer");
  const params = { sessionId, agentId: "native-conversation", executionId: "exec-conversation", intent: "start" as const, text: "Continue" };
  await host.call("sessions.nativeAgents.message", params, { commandId: "new-execution" });
  scheduler.advance(0);
  expect((await read()).session.nativeAgents!.find(agent => agent.id === params.agentId)?.execution).toMatchObject({ id: "exec-new-execution", state: "running" });
  await expect(host.call("sessions.nativeAgents.message", params)).rejects.toMatchObject({ wire: { code: "conflict", reason: "native_stale" } });
});

it("answers native interactions once while the owner's turn is idle, with execution and kind validation", async () => {
  const { host, scheduler, sessionId, read } = fixture();
  const target = { sessionId, agentId: "native-wait", executionId: "exec-wait" };
  await expect(host.call("sessions.nativeAgents.approve", { ...target, executionId: "old", requestId: "native-approval", decision: "allow" })).rejects.toMatchObject({ wire: { code: "conflict", reason: "native_stale" } });
  await expect(host.call("sessions.nativeAgents.approve", { ...target, requestId: "native-question", decision: "allow" })).rejects.toMatchObject({ wire: { code: "bad_request", reason: "invalid_params" } });
  await host.call("sessions.nativeAgents.approve", { ...target, requestId: "native-approval", decision: "allow" });
  scheduler.advance(0);
  await expect(host.call("sessions.nativeAgents.approve", { ...target, requestId: "native-approval", decision: "deny" })).rejects.toMatchObject({ wire: { code: "conflict", reason: "already_resolved" } });
  await host.call("sessions.nativeAgents.answer", { ...target, requestId: "native-question", reply: { kind: "answered", answers: { scope: ["focused"] } } });
  scheduler.advance(0);
  const value = await read();
  expect(value.status).toBe("idle");
  expect(value.session.nativeAgents!.find(agent => agent.id === "native-wait")).toMatchObject({ interactions: [], execution: { state: "running" }, lastOperation: { action: "answer", admission: "accepted" } });
});

it("uses the backend's missing, unsupported, unavailable and invalid-intent reasons without fallback", async () => {
  const { host, sessionId } = fixture();
  const stop = (agentId: string) => host.call("sessions.nativeAgents.stop", { sessionId, agentId, executionId: "exec" });
  await expect(stop("missing")).rejects.toMatchObject({ wire: { code: "not_found", reason: "native_agent_not_found" } });
  await expect(stop("native-read")).rejects.toMatchObject({ wire: { code: "unsupported", reason: "native_unsupported" } });
  await expect(stop("native-gone")).rejects.toMatchObject({ wire: { code: "unavailable", reason: "native_unavailable" } });
  await expect(host.call("sessions.nativeAgents.message", { sessionId, agentId: "native-stop", executionId: "exec-stop", intent: "steer", text: "Continue" })).rejects.toMatchObject({ wire: { code: "unsupported", reason: "native_unsupported" } });
  await expect(host.call("sessions.nativeAgents.message", { sessionId, agentId: "native-steer", executionId: "exec-steer", intent: "unknown", text: "Continue" })).rejects.toMatchObject({ wire: { code: "bad_request", reason: "invalid_params" } });
});
