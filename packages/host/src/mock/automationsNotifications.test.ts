import { afterEach, expect, it } from "vitest";
import { isKnownBlock, type Automation, type AutomationUpsert, type HostSession, type Notification, type PresentationIntent, type SessionSync } from "@minicode/protocol";
import { createManualScheduler, createMockHost } from "./index";
import { domains } from "./registry";
import type { MockDomain } from "./state";
import { createWireValidator } from "./validate.testHelpers";
import { WORLD } from "./world";

const originalDomains = domains.length;
afterEach(() => { domains.splice(originalDomains); });
const draft = (extra: Partial<AutomationUpsert> = {}): AutomationUpsert => ({
  id: "check", name: "Check changes", prompt: "Review the change", harness: "claude", model: "claude:opus-5-5", cwd: WORLD.demo[0].cwd,
  workspaceMode: "current", scheduleKind: "hourly", minute: 1, time: "09:00", dayOfWeek: 1,
  triggers: [{ id: "check-trigger", kind: extra.triggerKind ?? "time", event: extra.triggerEvent ?? "", scheduleKind: extra.scheduleKind ?? "hourly", minute: extra.minute ?? 1, time: extra.time ?? "09:00", dayOfWeek: extra.dayOfWeek ?? 1 }],
  missedRunGraceMinutes: 720, ...extra,
});
function fixture() {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() });
  scheduler.advance(0);
  return { scheduler, host };
}

it("starts a manual run even when its schedule is disabled", async () => {
  const f = fixture();
  await f.host.call("automations.upsert", { automation: draft({ enabled: false }) });
  const run = await f.host.call("automations.runNow", { id: "check" });
  expect(run.status).toBe("running");
  expect(run.sessionId).toBeDefined();
});

it("launches a remote automation on its target machine and observes that turn settling", async () => {
  const f = fixture(), env = "mock-remote";
  const project = (await f.host.call("projects.list", {}, { env }))[0];
  await f.host.call("automations.upsert", { automation: draft({ cwd: `remote://${env}${project.cwd}` }) });
  const run = await f.host.call("automations.runNow", { id: "check" });
  expect(run).toMatchObject({ status: "running", environmentId: env });
  expect(await f.host.call("sessions.list", { projectId: project.id }, { env })).toContainEqual(expect.objectContaining({ id: run.sessionId, automationId: "check" }));
  const rows: Automation[][] = [];
  f.host.subscribe("automations", {}, { snapshot: list => rows.push(list), event: list => rows.push(list) });
  let value!: HostSession;
  f.scheduler.advance(360);
  f.host.subscribe("session", { sessionId: run.sessionId! }, { snapshot: sync => { if (sync.kind === "snapshot") value = sync.value; }, event() {} }, { env });
  f.scheduler.advance(0);
  await f.host.call("sessions.approve", approval(value), { env });
  f.scheduler.advance(360);
  expect((await f.host.call("automations.runs.list", { id: "check" }))[0]).toMatchObject({ status: "succeeded", environmentId: env });
  expect(rows.at(-1)?.find(row => row.id === "check")?.lastRunStatus).toBe("succeeded");
});

it("refuses inbox triggers targeting a remote project", async () => {
  const f = fixture();
  await expect(f.host.call("automations.upsert", { automation: draft({ cwd: "remote://mock-remote/home/demo/src/api-gateway", triggerKind: "github", triggerEvent: "issue_opened" }) })).rejects.toMatchObject({ wire: { code: "bad_request", message: "Inbox triggers need a project on this computer. The Inbox does not watch projects on remote machines." } });
});

it("refuses an existing worktree on a different machine", async () => {
  const f = fixture();
  await expect(f.host.call("automations.upsert", { automation: draft({ cwd: "remote://mock-remote/home/demo/src/api-gateway", workspaceMode: "existing", worktreeCwd: "remote://other-machine/home/demo/src/api-gateway" }) })).rejects.toMatchObject({ wire: { reason: "remote_worktree_environment_mismatch" } });
});
// D82. Defect: home cannot mark an automation-started session because its summary lacks the automation.
it("the summary of an automation-started session carries its automationId, a plain session's none", async () => {
  const f = fixture();
  await f.host.call("automations.upsert", { automation: draft() });
  const run = await f.host.call("automations.runNow", { id: "check" });
  const rows = await f.host.call("sessions.list", { projectId: WORLD.demo[0].id });
  expect(rows.find(row => row.id === run.sessionId)?.automationId).toBe("check");
  expect(rows.filter(row => row.id !== run.sessionId).every(row => !("automationId" in row))).toBe(true);
});
async function session(f: ReturnType<typeof fixture>, id: string): Promise<HostSession> {
  let value!: HostSession;
  const subscription = f.host.subscribe("session", { sessionId: id }, {
    snapshot(sync: SessionSync) { if (sync.kind === "snapshot") value = sync.value; }, event() {},
  });
  f.scheduler.advance(0); subscription.close(); return value;
}
function approval(row: HostSession) {
  const block = row.session.blocks?.filter(isKnownBlock).find(block => block.role === "tool" && block.approval && !block.approval.decided);
  if (!block || block.role !== "tool" || !block.approval) throw new Error("Expected approval");
  return { sessionId: row.session.id, runId: row.runId!, requestId: block.approval.requestId, decision: "allow" as const };
}
async function settle(f: ReturnType<typeof fixture>, id: string) {
  f.scheduler.advance(360);
  await f.host.call("sessions.approve", approval(await session(f, id)));
  f.scheduler.advance(360);
}

it("runNow creates a saved session, publishes only background placement and settles its run", async () => {
  const f = fixture(), hints: PresentationIntent[] = [], lists: Automation[][] = [];
  f.host.subscribe("presentation.intents", {}, { snapshot() {}, event: row => hints.push(row) });
  f.host.subscribe("automations", {}, { snapshot: rows => lists.push(rows), event: rows => lists.push(rows) });
  f.scheduler.advance(0);
  await f.host.call("automations.upsert", { automation: draft() });
  const run = await f.host.call("automations.runNow", { id: "check" }, { commandId: "manual" });
  f.scheduler.advance(0);
  expect(run).toMatchObject({ status: "running", trigger: "manual" });
  expect(hints).toEqual([{ type: "openSession", params: { sessionId: run.sessionId, placement: "background" } }]);
  expect((await f.host.call("automations.runNow", { id: "check" }, { commandId: "manual" })).id).toBe(run.id);
  expect((await session(f, run.sessionId!)).session.blocks?.[0]).toMatchObject({ role: "user", text: "Review the change" });
  await settle(f, run.sessionId!);
  expect(await f.host.call("automations.runs.list", { id: "check" })).toEqual([expect.objectContaining({ id: run.id, status: "succeeded" })]);
  expect((await f.host.call("automations.runs.list", { id: "check" }))[0]).not.toHaveProperty("prompt");
  expect(lists[lists.length - 1]?.find(row => row.id === "check")?.lastRunStatus).toBe("succeeded");
});

it("new-worktree launch integrates the real worktrees domain before creating the session", async () => {
  const f = fixture();
  await f.host.call("automations.upsert", { automation: draft({ workspaceMode: "worktree", reuseSession: true }) });
  const run = await f.host.call("automations.runNow", { id: "check" });
  expect(run.status).toBe("running");
  const created = await session(f, run.sessionId!);
  const trees = await f.host.call("worktrees.list", { projectId: WORLD.demo[0].id });
  const tree = trees.worktrees.find(tree => tree.path === created.session.worktreeCwd);
  expect(tree).toMatchObject({ isMain: false, branch: expect.stringMatching(/^automation\/check-/) });
  expect(created.session.cwd).toBe(WORLD.demo[0].cwd);
  expect(created.session.worktreeCwd).not.toBe(WORLD.demo[0].cwd);
  expect((await f.host.call("files.readText", { path: created.session.worktreeCwd + "/src/main.ts" })).content).toContain("Hello, Minicode!");
});

it("reuses only an idle session in the requested checkout and reports failed turns", async () => {
  const f = fixture();
  await f.host.call("automations.upsert", { automation: draft({ reuseSession: true }) });
  const first = await f.host.call("automations.runNow", { id: "check" });
  await settle(f, first.sessionId!);
  await f.host.call("automations.upsert", { automation: draft({ reuseSession: true, prompt: "fail the check" }) });
  const next = await f.host.call("automations.runNow", { id: "check" });
  expect(next.sessionId).toBe(first.sessionId);
  await settle(f, next.sessionId!);
  expect((await f.host.call("automations.runs.list", { id: "check" }))[0]).toMatchObject({ status: "failed", error: "Mock turn failed" });
});

it("reuses an idle worktree session only while the requested checkout stays the same", async () => {
  const f = fixture();
  const tree = await f.host.call("worktrees.create", { projectId: WORLD.demo[0].id, branch: "mc/automation-reuse", base: "HEAD", existing: false });
  await f.host.call("automations.upsert", { automation: draft({ workspaceMode: "existing", worktreeCwd: tree.path, reuseSession: true }) });
  const first = await f.host.call("automations.runNow", { id: "check" });
  expect(first.status).toBe("running");
  await settle(f, first.sessionId!);
  const second = await f.host.call("automations.runNow", { id: "check" });
  expect(second.sessionId).toBe(first.sessionId);
  await settle(f, second.sessionId!);
  await f.host.call("automations.upsert", { automation: draft({ workspaceMode: "current", reuseSession: true }) });
  const current = await f.host.call("automations.runNow", { id: "check" });
  expect(current.sessionId).not.toBe(first.sessionId);
  expect((await session(f, current.sessionId!)).session).toMatchObject({ cwd: WORLD.demo[0].cwd });
  expect((await session(f, current.sessionId!)).session.worktreeCwd).toBeUndefined();
});

it("the scheduler runs enabled definitions, advances the schedule and leaves disabled ones alone", async () => {
  const f = fixture();
  await f.host.call("automations.upsert", { automation: draft() });
  await f.host.call("automations.upsert", { automation: draft({ id: "off", enabled: false }) });
  f.scheduler.advance(60000);
  await Promise.resolve(); await Promise.resolve();
  expect(await f.host.call("automations.runs.list", { id: "check" })).toEqual([expect.objectContaining({ trigger: "scheduled", scheduledFor: 60000, status: "running" })]);
  expect(await f.host.call("automations.runs.list", { id: "off" })).toEqual([]);
  await f.host.call("automations.delete", { id: "check" });
  await expect(f.host.call("automations.runNow", { id: "check" })).rejects.toMatchObject({ wire: { code: "not_found" } });
});

it("upsert refuses byte and trigger limits without publishing a partial change", async () => {
  const f = fixture();
  await expect(f.host.call("automations.upsert", { automation: draft({ name: "é".repeat(101) }) })).rejects.toMatchObject({ wire: { code: "limit_exceeded", message: "max_automation_name=200, asked for 202" } });
  await expect(f.host.call("automations.upsert", { automation: draft({ triggers: Array.from({ length: 21 }, () => ({ kind: "time" })) }) })).rejects.toMatchObject({ wire: { message: "max_automation_triggers=20, asked for 21" } });
  await expect(f.host.call("automations.upsert", { automation: draft({ triggers: [{ kind: "unknown" }] }) })).rejects.toMatchObject({ wire: { reason: "unknown_trigger_kind" } });
  await expect(f.host.call("automations.runNow", { id: "check" })).rejects.toMatchObject({ wire: { code: "not_found" } });
});

it("a turn raised before any UI subscribes still produces approval, question and finished intents", async () => {
  const f = fixture();
  const created = await f.host.call("sessions.create", { projectId: WORLD.demo[0].id, harness: "claude", model: "claude:opus-5-5", runtimeMode: "supervised", initialMessage: { text: "question first" } });
  f.scheduler.advance(360);
  let rows: Notification[] = [];
  f.host.subscribe("notifications", {}, { snapshot: value => { rows = value; }, event: value => { rows = value; } });
  f.scheduler.advance(0);
  const input = rows.find(row => row.sessionId === created.sessionId)!;
  expect(input).toMatchObject({ kind: "approval", category: "agentInput" });
  expect(await f.host.call("notifications.claim", { ids: [input.id, input.id] })).toHaveLength(1);
  expect(await f.host.call("notifications.claim", { ids: [input.id] })).toEqual([]);
  await f.host.call("sessions.approve", approval(await session(f, created.sessionId)));
  f.scheduler.advance(120);
  const waiting = await session(f, created.sessionId);
  expect(rows.some(row => row.sessionId === created.sessionId && row.kind === "question")).toBe(true);
  await f.host.call("sessions.answer", { sessionId: created.sessionId, runId: waiting.runId!, requestId: waiting.session.pendingQuestion!.requestId, reply: { kind: "skipped" } });
  f.scheduler.advance(240);
  expect(rows.some(row => row.sessionId === created.sessionId && row.kind === "finished")).toBe(true);
});

it("fires reminders once, consumes clicks once and never clears a newer reminder with an old click", async () => {
  const f = fixture(), sessionId = "session-rich";
  await f.host.call("reminders.set", { sessionId, dueAt: 100 });
  let rows: Notification[] = [];
  f.host.subscribe("notifications", {}, { snapshot: value => { rows = value; }, event: value => { rows = value; } });
  f.scheduler.advance(5000);
  const id = `reminder:${sessionId}:100`;
  expect(rows.filter(row => row.id === id)).toHaveLength(1);
  expect((await f.host.call("reminders.list", {})).find(row => row.sessionId === sessionId)?.firedAt).toBe(5000);
  await f.host.call("reminders.set", { sessionId, dueAt: 10000 });
  await f.host.call("reminders.clear", { sessionId, expectedDueAt: 100 });
  await f.host.call("notifications.open", { id });
  expect(await f.host.call("notifications.consumeOpen", { ids: [id] })).toHaveLength(1);
  expect(await f.host.call("notifications.consumeOpen", { ids: [id] })).toEqual([]);
  expect((await f.host.call("reminders.list", {})).find(row => row.sessionId === sessionId)?.dueAt).toBe(10000);
  f.scheduler.advance(5000);
  await f.host.call("notifications.open", { id: `reminder:${sessionId}:10000` });
  await f.host.call("notifications.consumeOpen", { ids: [`reminder:${sessionId}:10000`] });
  expect((await f.host.call("reminders.list", {})).find(row => row.sessionId === sessionId)).toBeUndefined();
});

it("refuses unsent sessions and reminder dates beyond the backend timestamp range", async () => {
  const f = fixture();
  const created = await f.host.call("sessions.create", { projectId: WORLD.demo[0].id, harness: "claude", model: "claude:opus-5-5", runtimeMode: "supervised" });
  await expect(f.host.call("reminders.set", { sessionId: created.sessionId, dueAt: 100 })).rejects.toMatchObject({ wire: { code: "bad_request" } });
  await expect(f.host.call("reminders.set", { sessionId: "session-rich", dueAt: 253402300800000 })).rejects.toMatchObject({ wire: { code: "limit_exceeded", message: "reminder_due_at_ms=253402300799999, asked for 253402300800000" } });
});

it("summarizes missed occurrences and launches only the latest after a clock jump", async () => {
  const scheduler = createManualScheduler();
  let offset = 0;
  const host = createMockHost({ scenario: "demo", scheduler: { now: () => offset + scheduler.now(), setTimeout: scheduler.setTimeout }, validate: createWireValidator() });
  scheduler.advance(0);
  await host.call("automations.upsert", { automation: draft({ missedRunGraceMinutes: 0 }) });
  offset = 3 * 3600000 + 60000;
  scheduler.advance(30000);
  await Promise.resolve(); await Promise.resolve();
  const runs = await host.call("automations.runs.list", { id: "check" });
  expect(runs).toHaveLength(2);
  expect(runs[0]).toMatchObject({ status: "running", scheduledFor: 10860000 });
  expect(runs[1]).toMatchObject({ status: "skipped", missed: { count: 3, first: 60000, last: 7260000, capped: false } });
});

it("returns only the newest hundred runs without prompts, and respects project muting", async () => {
  domains.push({ createSlice: () => ({}), methods: {}, topics: {}, initialize(ctx) {
    ctx.slice("automations").runs = Array.from({ length: 101 }, (_, index) => ({ id: String(101 - index), automationId: "daily-review", trigger: "manual", status: "succeeded", createdAt: 101 - index, scheduledFor: 101 - index, prompt: "private prompt" }));
  } });
  const f = fixture();
  const runs = await f.host.call("automations.runs.list", { id: "daily-review" });
  expect(runs).toHaveLength(100);
  expect(runs[0].id).toBe("101"); expect(runs[99].id).toBe("2");
  expect(runs.every(run => !("prompt" in run))).toBe(true);
  await f.host.call("settings.set", { key: "notifications.projects", value: { [`local:${WORLD.demo[0].cwd}`]: { muted: "forever", disabled: [] } } });
  const created = await f.host.call("sessions.create", { projectId: WORLD.demo[0].id, harness: "claude", model: "claude:opus-5-5", runtimeMode: "supervised", initialMessage: { text: "Review" } });
  f.scheduler.advance(360);
  let rows: Notification[] = [];
  f.host.subscribe("notifications", {}, { snapshot: value => { rows = value; }, event: value => { rows = value; } });
  f.scheduler.advance(0);
  expect(rows.some(row => row.sessionId === created.sessionId)).toBe(false);
});

it("rejects a save with mustExist for a deleted automation instead of recreating it", async () => {
  const f = fixture();
  await f.host.call("automations.upsert", { automation: draft() });
  await f.host.call("automations.delete", { id: "check" });
  await expect(f.host.call("automations.upsert", { automation: draft(), mustExist: true })).rejects.toMatchObject({ wire: { code: "not_found", reason: "automation_not_found" } });
  expect(await f.host.call("automations.upsert", { automation: draft(), mustExist: false })).toMatchObject({ id: "check" });
});

it("computes nextRunAt itself: keeps it across a rename, drops it when disabled", async () => {
  const f = fixture();
  const first = await f.host.call("automations.upsert", { automation: draft() });
  expect(first.nextRunAt).toBeGreaterThan(0);
  const renamed = await f.host.call("automations.upsert", { automation: draft({ name: "Renamed" }) });
  expect(renamed.nextRunAt).toBe(first.nextRunAt);
  const moved = await f.host.call("automations.upsert", { automation: draft({ minute: 30 }) });
  expect(moved.nextRunAt).not.toBe(first.nextRunAt);
  const off = await f.host.call("automations.upsert", { automation: draft({ enabled: false }) });
  expect(off.nextRunAt).toBeUndefined();
});

it("seeds a fixture row's next run by the mock's own rule, not a stored far-future value", async () => {
  const f = fixture();
  let rows: Automation[] = [];
  f.host.subscribe("automations", {}, { snapshot: list => { rows = list; }, event: list => { rows = list; } });
  f.scheduler.advance(0);
  const seeded = rows.find(row => row.id === "daily-review")!;
  expect(seeded.nextRunAt).toBeGreaterThan(0);
  expect(seeded.nextRunAt).toBeLessThanOrEqual(7 * 24 * 60 * 60 * 1000);
});
