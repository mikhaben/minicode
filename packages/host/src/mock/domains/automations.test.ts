import { expect, it } from "vitest";
import type { Automation, AutomationUpsert, HostSession } from "@minicode/protocol";
import { createManualScheduler, createMockHost } from "../index";
import { createWireValidator } from "../validate.testHelpers";

it.each([false, true])("refuses omitted, null and empty triggers without changing saved definitions (wire validation: %s)", async validated => {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "demo", scheduler, ...(validated ? { validate: createWireValidator() } : {}) });
  let rows: Automation[] = [];
  const subscription = host.subscribe("automations", {}, { snapshot: value => { rows = value; }, event: value => { rows = value; } });
  scheduler.advance(0);
  const saved = rows[0];
  const before = JSON.stringify(rows);
  const { triggers: _triggers, ...omitted } = saved;
  await expect(host.call("automations.upsert", { automation: { ...omitted, name: "Refused edit" } as AutomationUpsert })).rejects.toMatchObject({
    wire: { code: "bad_request", message: "automations.upsert params at automation: missing field `triggers`" },
  });
  await expect(host.call("automations.upsert", { automation: { ...saved, name: "Refused edit", triggers: null } as unknown as AutomationUpsert })).rejects.toMatchObject({
    wire: { code: "bad_request" },
  });
  await expect(host.call("automations.upsert", { automation: { ...saved, name: "Refused edit", triggers: [] } })).rejects.toMatchObject({
    wire: { code: "bad_request", reason: "invalid_trigger", message: "The automation's triggers must contain at least one trigger." },
  });
  scheduler.advance(0);
  expect(JSON.stringify(rows)).toBe(before);
  expect(await host.call("automations.upsert", { automation: { ...saved, name: "Accepted edit" } })).toMatchObject({ name: "Accepted edit", triggers: saved.triggers });
  subscription.close();
});

it("validates a target session and runs each run in a run session attached below it", async () => {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator(), app: "minibot" });
  let rows: Automation[] = [];
  host.subscribe("automations", {}, { snapshot: value => { rows = value; }, event: value => { rows = value; } });
  scheduler.advance(0);
  const project = (await host.call("projects.list", {}))[0]!;
  const { sessionId } = await host.call("sessions.create", { projectId: project.id, harness: "claude", model: "claude:sonnet-5", runtimeMode: "full-access" }, { commandId: "home" });
  const routine: AutomationUpsert = { ...rows[0]!, id: "routine", cwd: project.cwd, workspaceMode: "current", reuseSession: false, targetSessionId: sessionId };
  for (const [change, message] of [
    [{ cwd: "/elsewhere" }, "cwd must be the project folder of the targetSessionId session."],
    [{ targetSessionId: "session-rich" }, "targetSessionId must name a live session of this app."],
  ] as const) await expect(host.call("automations.upsert", { automation: { ...routine, ...change } })).rejects.toMatchObject({ wire: { code: "bad_request", message } });
  expect((await host.call("automations.upsert", { automation: routine })).app).toBe("minibot");
  const run = await host.call("automations.runNow", { id: "routine" }, { commandId: "run" });
  expect(run).toMatchObject({ status: "running", path: "runSession" });
  expect(run.sessionId).not.toBe(sessionId);
  const placed = (await host.call("sessions.list", { projectId: project.id })).find(row => row.id === run.sessionId);
  expect(placed?.parentSessionId).toBe(sessionId);
});

const readSession = (host: ReturnType<typeof createMockHost>, scheduler: ReturnType<typeof createManualScheduler>, sessionId: string) => new Promise<HostSession>(resolve => {
  const sub = host.subscribe("session", { sessionId, view: "chat" }, { snapshot(value) { if (value.kind === "snapshot") { sub.close(); resolve(value.value); } }, event() {} });
  scheduler.advance(0);
});
async function routineWorld() {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator(), app: "minibot" });
  let rows: Automation[] = [];
  host.subscribe("automations", {}, { snapshot: value => { rows = value; }, event: value => { rows = value; } });
  scheduler.advance(0);
  const project = (await host.call("projects.list", {}))[0]!;
  const { sessionId } = await host.call("sessions.create", { projectId: project.id, harness: "claude", model: "claude:sonnet-5", runtimeMode: "full-access" }, { commandId: "home" });
  const routine: AutomationUpsert = { ...rows[0]!, id: "routine", name: "Morning brief", prompt: "Summarize my day", cwd: project.cwd, workspaceMode: "current", reuseSession: false, targetSessionId: sessionId };
  await host.call("automations.upsert", { automation: routine });
  return { scheduler, host, project, sessionId, routine };
}

async function routineSaved(host: ReturnType<typeof createMockHost>, scheduler: ReturnType<typeof createManualScheduler>): Promise<Automation> {
  return new Promise(resolve => {
    const sub = host.subscribe("automations", {}, { snapshot(rows) { sub.close(); resolve(rows.find(row => row.id === "routine")!); }, event() {} });
    scheduler.advance(0);
  });
}

// Plan task 3.2. Defect: an automation saved without its target keeps sending into the old session.
it("a run opens a new session once the target is cleared", async () => {
  const { host, sessionId, routine } = await routineWorld();
  const { targetSessionId: _target, ...cleared } = routine;
  await host.call("automations.upsert", { automation: cleared, mustExist: true });
  const run = await host.call("automations.runNow", { id: "routine" }, { commandId: "run" });
  expect(run.sessionId).toBeDefined();
  expect(run.sessionId).not.toBe(sessionId);
});

// Plan task 1.1. Defects: the mock accepts a 101st automation, or refuses an edit at the limit.
it("names max_automations on the 101st automation of an app, and an edit at the limit still saves", async () => {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "empty", scheduler, app: "minibot" });
  scheduler.advance(0);
  const project = await host.call("projects.open", { cwd: "/synthetic" });
  const definition = (id: string): AutomationUpsert => ({ id, name: id, prompt: "Go", harness: "claude", model: "claude:opus-5-5", cwd: project.cwd, workspaceMode: "current", scheduleKind: "daily", time: "09:00", minute: 0, dayOfWeek: 1, missedRunGraceMinutes: 720,
    triggers: [{ id: `${id}-t`, kind: "time", event: "daily", scheduleKind: "daily", time: "09:00", minute: 0, dayOfWeek: 1 }] });
  for (let i = 0; i < 100; i++) await host.call("automations.upsert", { automation: definition(`a${i}`) });
  await expect(host.call("automations.upsert", { automation: definition("a100") })).rejects.toThrow("max_automations=100, asked for 101");
  await expect(host.call("automations.upsert", { automation: { ...definition("a0"), name: "Edited" }, mustExist: true })).resolves.toMatchObject({ name: "Edited" });
});

// Plan task 1.1. Defect: the mock drops an option between the definition and the session it starts.
it("a run's session takes the definition's title, mascot and agent mode", async () => {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "demo", scheduler });
  let rows: Automation[] = [];
  host.subscribe("automations", {}, { snapshot: value => { rows = value; }, event: value => { rows = value; } });
  scheduler.advance(0);
  const project = (await host.call("projects.list", {}))[0]!;
  await host.call("automations.upsert", { automation: { ...rows[0]!, id: "options", cwd: project.cwd, workspaceMode: "current", title: "Run title", mascot: "frog", agentMode: "off" } });
  const run = await host.call("automations.runNow", { id: "options" }, { commandId: "run" });
  const session = await readSession(host, scheduler, run.sessionId!);
  expect(session.session.title).toBe("Run title");
  expect(session.attributes?.["app:minicode"]).toMatchObject({ mascot: "frog" });
  expect(session.agentMode).toBe("off");
});

it("links a session's automations, and an archive pauses those that deliver into it", async () => {
  const { scheduler, host, project, sessionId, routine } = await routineWorld();
  await host.call("automations.upsert", { automation: { ...routine, enabled: true } });
  await host.call("automations.grant", { id: "routine", sessionId });
  expect(await host.call("automations.links", { sessionId })).toEqual([{ automationId: "routine", name: "Morning brief", enabled: true, sessionId, relation: "delivers" }]);
  await host.call("sessions.update", { projectId: project.id, sessionId, archived: true });
  expect((await routineSaved(host, scheduler)).enabled).toBe(false);
});
