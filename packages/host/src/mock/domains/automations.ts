import { isKnownBlock, type Automation, type AutomationRun, type AutomationSender, type AutomationTrigger, type AutomationUpsert, type HostSession, type SessionReminder } from "@minicode/protocol";
import { checkLimit, HostError, serverError } from "../../errors";
import * as demo from "../fixtures/demo/automations";
import * as empty from "../fixtures/empty/automations";
import * as stress from "../fixtures/stress/automations";
import * as agents from "../fixtures/agents/automations";
import { localWorld } from "../worldDescriptor";
import type { MethodHandler, MockContext, MockDomain } from "../state";
import { appOf, getSession, onTurnEvent, PROMPT_CHARS, queueAutomationMessage, saveSession, turnMethods } from "../turns";
import { foldersDomain } from "./folders";
import { notify } from "./notifications";
import { openSession } from "./presentation";
import { worktreesDomain } from "./worktrees";

declare module "../state" {
  interface MockSlices {
    /** `anchors` maps a targeted run to the queued message whose turn settles it (D352). */
    automations: { rows: Map<string, Automation>; runs: AutomationRun[]; reminders: Map<string, SessionReminder>; turns: Map<string, string>; anchors: Map<string, string>; reports: Map<string, { target: string; automation: AutomationSender }>; observed: Set<string | undefined>; revision: number; lostAt: Map<string, number>; seen: Map<string, number> };
  }
}
const fixtures = { demo, empty, stress, agents };
const bytes = (value: string) => new TextEncoder().encode(value).length;
function validateTrigger(trigger: AutomationTrigger): void {
  if (trigger.kind === "unknown") throw serverError("unsupported", "This trigger kind isn't supported", "unknown_trigger_kind");
  if (trigger.scheduleKind === "unknown") throw serverError("unsupported", "This schedule kind isn't supported", "unknown_schedule_kind");
  if (trigger.scheduleKind === "cron" && trigger.cron?.trim().split(/\s+/).length !== 5)
    throw serverError("bad_request", "cron must have five fields (minute hour day month weekday)", "invalid_trigger");
  if ((trigger.minute ?? 0) < 0 || (trigger.minute ?? 0) > 59 || (trigger.dayOfWeek ?? 1) < 0 || (trigger.dayOfWeek ?? 1) > 6 || !/^([01]\d|2[0-3]):[0-5]\d$/.test(trigger.time ?? "09:00"))
    throw serverError("bad_request", "Choose a valid schedule time, minute and weekday", "invalid_trigger");
  checkLimit("max_trigger_event", 200, bytes(trigger.event ?? ""));
  checkLimit("max_trigger_repos", 50, trigger.repos?.length ?? 0);
  for (const repo of [...(trigger.repos ?? []), trigger.repo ?? ""]) checkLimit("max_trigger_repo", 400, bytes(repo));
  checkLimit("max_trigger_branch", 400, bytes(trigger.branch ?? ""));
  checkLimit("max_trigger_actor", 200, bytes(trigger.actor ?? ""));
  checkLimit("max_trigger_labels", 20, trigger.labels?.length ?? 0);
  for (const label of trigger.labels ?? []) checkLimit("max_trigger_label", 200, bytes(label));
  if (trigger.kind === "time" && (trigger.labels?.length || trigger.ignoreBots || trigger.ignoreDrafts))
    throw serverError("bad_request", "A time trigger takes no labels, ignoreBots or ignoreDrafts filter.", "invalid_trigger");
  if (trigger.ignoreDrafts && (trigger.event?.trim() === "draft_opened" || trigger.event?.trim() === "issue_opened"))
    throw serverError("bad_request", "ignoreDrafts doesn't apply to draft_opened or issue_opened.", "invalid_trigger");
}
function validate(ctx: MockContext, row: AutomationUpsert): void {
  const invalid = (message: string) => { throw serverError("bad_request", message, "invalid_automation"); };
  if (!/^[A-Za-z0-9_-]{1,80}$/.test(row.id)) invalid("An automation id is 1 to 80 letters, digits, '-' or '_'.");
  for (const [name, max, value] of [
    ["max_automation_name", 200, row.name],
    ["max_automation_worktree_cwd", 1000, row.worktreeCwd ?? ""], ["max_automation_folder_id", 80, row.sessionFolderId ?? ""],
    ["max_trigger_event", 200, row.triggerEvent ?? ""],
  ] as const) checkLimit(name, max, bytes(value));
  checkLimit("max_automation_prompt", PROMPT_CHARS, [...row.prompt].length);
  if (!ctx.slice("models").models[row.harness]) invalid("The automation's harness isn't one this daemon knows.");
  checkLimit("automation_fallback_models", MAX_FALLBACK_MODELS, row.fallbackModels?.length ?? 0);
  for (const model of row.fallbackModels ?? []) if (!ctx.slice("models").models[model.harness]?.some(entry => entry.id === model.model)) invalid(`Unknown fallback model ${model.harness} ${model.model}; run models list for exact model IDs.`);
  if (row.runtimeMode === "unknown") invalid("The automation's runtime mode isn't one this daemon knows.");
  if (row.workspaceMode === "unknown") invalid("The automation's workspace mode isn't one this daemon knows.");
  if (row.missedRunGraceMinutes < 0 || row.missedRunGraceMinutes > 43200) invalid("The missed-run grace period is 0 to 43200 minutes.");
  validateTrigger({ kind: row.triggerKind ?? "time", event: row.triggerEvent, scheduleKind: row.scheduleKind, cron: row.cron, minute: row.minute, time: row.time, dayOfWeek: row.dayOfWeek });
  if (row.triggers.length === 0) throw serverError("bad_request", "The automation's triggers must contain at least one trigger.", "invalid_trigger");
  checkLimit("max_automation_triggers", 20, row.triggers.length);
  row.triggers.forEach(validateTrigger);
  if (!row.name.trim() || !row.prompt.trim() || !row.cwd.trim() || row.workspaceMode === "existing" && !row.worktreeCwd?.trim())
    throw serverError("bad_request", "Choose a name, prompt, project and an existing worktree when required.");
  if (row.cwd.startsWith("remote://") && row.triggers.some(trigger => trigger.kind !== "time"))
    throw serverError("bad_request", "Inbox triggers need a project on this computer. The Inbox does not watch projects on remote machines.");
  if (row.cwd.startsWith("remote://") && row.workspaceMode === "existing" && row.worktreeCwd?.startsWith("remote://") && row.cwd.split("/")[2] !== row.worktreeCwd.split("/")[2])
    throw serverError("bad_request", `The existing worktree ${JSON.stringify(row.worktreeCwd)} is on another machine than the automation's project.`, "remote_worktree_environment_mismatch");
  if (row.title != null) {
    if (!row.title.trim()) invalid("The automation's title is blank.");
    checkLimit("session_title_chars", 200, Array.from(row.title).length);
  }
  if (row.mascot != null && !/^[a-z0-9-]{1,32}$/.test(row.mascot)) invalid("The automation's mascot is 1 to 32 of lowercase letters, digits or '-'.");
  if (row.worktreeBase != null && (!row.worktreeBase.trim() || row.worktreeBase.includes("\0"))) invalid("The automation's worktreeBase is blank or holds NUL.");
  if (row.agentMode != null && row.agentMode !== "orchestrate" && row.agentMode !== "off") invalid("The automation's agentMode is orchestrate or off.");
}
function validateTarget(ctx: MockContext, row: AutomationUpsert, app: string): void {
  if (!row.targetSessionId) return;
  const invalid = (message: string) => { throw serverError("bad_request", message, "invalid_automation"); };
  if (row.cwd.startsWith("remote://")) invalid("cwd must be a project on this computer when targetSessionId is set.");
  const target = ctx.slice("sessions").get(row.targetSessionId);
  const kept = ctx.slice("automations").rows.get(row.id)?.targetSessionId === row.targetSessionId;
  if (!target || target.app !== app || target.archived) {
    if (!kept) invalid("targetSessionId must name a live session of this app.");
    if (row.enabled !== false) throw targetLost(target ? TARGET_ARCHIVED : TARGET_DELETED);
    return;
  }
  if (isRunSession(target)) invalid("targetSessionId names an automation's run session, which ends with its run.");
  if (ctx.slice("projects").find(project => project.id === target.projectId)?.cwd !== row.cwd) invalid("cwd must be the project folder of the targetSessionId session.");
}
const TARGET_ARCHIVED = "The session this automation delivers into is archived. Restore that session or retarget the automation to run it again.";
const TARGET_DELETED = "The session this automation delivers into was deleted. Retarget the automation to run it again.";
const RUN_TARGET_ARCHIVED = "Its session was archived.", RUN_TARGET_DELETED = "Its session was deleted.";
const targetLost = (message: string) => serverError("conflict", message, "automation_target_lost");
const FAILURES_BEFORE_PAUSE = 3, MAX_FALLBACK_MODELS = 5;
const RUN_ATTRIBUTES = "module:automations";
const isRunSession = (session: HostSession) => session.attributes?.[RUN_ATTRIBUTES]?.["run.automation_id"] !== undefined;
function targetState(ctx: MockContext, row: Automation): "live" | "archived" | "deleted" | undefined {
  if (!row.targetSessionId) return undefined;
  const target = ctx.slice("sessions").get(row.targetSessionId);
  return !target || target.app !== row.app ? "deleted" : target.archived ? "archived" : "live";
}
function noteRun(ctx: MockContext, row: Automation, run: AutomationRun): void {
  if (run.status === "succeeded") { delete row.failure; row.failedInARow = 0; return; }
  if (run.status !== "failed" && run.status !== "interrupted") return;
  row.failure = { runId: run.id, at: run.completedAt ?? run.createdAt, reason: run.error ?? "The run failed.", ...(run.sessionId ? { sessionId: run.sessionId } : {}), ...(row.targetSessionId && !run.path ? { undelivered: true } : {}) };
  if (run.status === "interrupted") return;
  row.failedInARow = (row.failedInARow ?? 0) + 1;
  if (row.enabled !== false && row.failedInARow >= FAILURES_BEFORE_PAUSE) {
    row.enabled = false; delete row.nextRunAt; row.pauseCause = "repeatedFailures";
    for (const waiting of ctx.slice("automations").runs) if (waiting.automationId === row.id && waiting.status === "waiting") { waiting.status = "cancelled"; waiting.completedAt = ctx.scheduler.now(); }
  }
}
function finishRun(ctx: MockContext, run: AutomationRun, status: AutomationRun["status"], error?: string | null): void {
  run.status = status; run.completedAt = ctx.scheduler.now(); run.error = error ?? null;
  const row = ctx.slice("automations").rows.get(run.automationId);
  if (row) noteRun(ctx, row, run);
}
/** BE automations store.rs `MAX_AUTOMATIONS` (policy, plan 2026-10-30-agent-automations): per app, disabled ones included. */
const MAX_AUTOMATIONS = 100;
// Backend review plan PD6: three active event runs, 100 waiting; newest 100 finished retained.
const MAX_ACTIVE_EVENT_RUNS = 3, MAX_PENDING_EVENT_RUNS = 100, FINISHED_HISTORY = 100;
const unfinished = (run: AutomationRun) => run.status === "pending" || run.status === "running" || run.status === "waiting";
function activeEvent(ctx: MockContext, run: AutomationRun): boolean {
  if (run.trigger !== "event" || run.status !== "pending" && run.status !== "running") return false;
  const anchor = ctx.slice("automations").anchors.get(run.id);
  const target = run.sessionId ? ctx.slice("sessions").get(run.sessionId) : undefined;
  return !(target?.archived && anchor && target.session.queuedMessages?.some(message => message.id === anchor));
}
/** BE: an upsert replaces the definition, so an optional field the save leaves out is gone. */
const OPTIONAL_DEFINITION = ["targetSessionId", "worktreeBase", "title", "agentMode", "mascot", "creatorSessionId"] as const;
function subtree(ctx: MockContext, sessionId: string): string[] {
  const members: string[] = [], pending = [sessionId];
  while (pending.length) {
    const id = pending.pop()!;
    if (members.includes(id)) continue;
    members.push(id);
    const children = [...ctx.slice("sessions").values()].filter(value => value.session.parentSessionId === id)
      .sort((a, b) => a.createdAt - b.createdAt || a.session.id.localeCompare(b.session.id));
    pending.push(...children.map(value => value.session.id).reverse());
  }
  return members;
}
export function pauseDeliveries(ctx: MockContext, app: string, sessions: string[]): AutomationSender[] {
  const paused: AutomationSender[] = [];
  let changed = false;
  for (const row of ctx.slice("automations").rows.values()) {
    if (row.app !== app || !row.targetSessionId || !sessions.includes(row.targetSessionId)) continue;
    changed = true;
    if (row.enabled !== false) {
      row.enabled = false; delete row.nextRunAt; row.updatedAt = ctx.scheduler.now(); row.pauseCause = "targetLost"; ctx.slice("automations").lostAt.set(row.id, ctx.scheduler.now());
      paused.push({ id: row.id, name: row.name });
    }
    const reason = ctx.slice("sessions").has(row.targetSessionId) ? RUN_TARGET_ARCHIVED : RUN_TARGET_DELETED;
    for (const run of ctx.slice("automations").runs) {
      if (run.automationId !== row.id || !unfinished(run)) continue;
      run.status = "cancelled"; run.completedAt = ctx.scheduler.now(); run.error = reason;
    }
  }
  if (changed) publish(ctx);
  return paused;
}
export function keepRunTitles(ctx: MockContext, sessionId: string, title: string): void {
  for (const run of ctx.slice("automations").runs) if (run.sessionId === sessionId) run.session = { sessionId, title, state: "deleted" };
}
function publish(ctx: MockContext): void {
  const state = ctx.slice("automations");
  const retained = new Set<string>();
  const counts = new Map<string, number>();
  for (const run of state.runs) {
    if (unfinished(run)) { retained.add(run.id); continue; }
    const count = (counts.get(run.automationId) ?? 0) + 1;
    counts.set(run.automationId, count);
    if (count <= FINISHED_HISTORY) retained.add(run.id);
  }
  state.runs = state.runs.filter(run => retained.has(run.id));
  for (const row of state.rows.values()) {
    const runs = state.runs.filter(run => run.automationId === row.id);
    const summary = runs.find(run => !unfinished(run)) ?? runs.find(run => run.status !== "waiting") ?? runs[0];
    if (summary) { row.lastRunStatus = summary.status; row.lastRunAt = summary.createdAt; row.lastRunError = summary.error ?? null; }
    describe(ctx, row);
  }
  ctx.publish("automations", () => true, { kind: "event", data: [...ctx.slice("automations").rows.values()], cursor: String(++ctx.slice("automations").revision) });
}
function describe(ctx: MockContext, row: Automation): void {
  const state = targetState(ctx, row);
  if (state) row.targetSession = { sessionId: row.targetSessionId!, title: ctx.slice("sessions").get(row.targetSessionId!)?.session.title ?? row.targetSession?.title, state };
  else delete row.targetSession;
  row.runInProgress = ctx.slice("automations").runs.some(run => run.automationId === row.id && (run.status === "pending" || run.status === "running"));
  row.status = state === "deleted" ? "brokenDeleted" : state === "archived" ? "brokenArchived" : row.enabled === false ? "paused" : row.runInProgress ? "running" : row.failure ? "failed" : "ok";
  const lost = state === "deleted" || state === "archived";
  const issue = lost ? { kind: "lostTarget" as const, at: ctx.slice("automations").lostAt.get(row.id) ?? row.updatedAt } : row.failure ? { kind: "failure" as const, at: row.failure.at } : undefined;
  if (issue) row.issue = { ...issue, unseen: (ctx.slice("automations").seen.get(row.id) ?? -Infinity) < issue.at };
  else delete row.issue;
}
function definition(ctx: MockContext, id: string): Automation {
  const row = ctx.slice("automations").rows.get(id);
  if (!row) throw serverError("not_found", `Automation ${id} not found`);
  return row;
}
function nextAt(trigger: AutomationTrigger, after: number): number {
  const start = new Date(after);
  // The mock doesn't read expressions: a cron trigger runs at the top of each hour.
  if (trigger.scheduleKind === "cron") return nextAt({ ...trigger, scheduleKind: "hourly", minute: 0 }, after);
  if (trigger.scheduleKind === "hourly") {
    start.setMinutes(trigger.minute ?? 0, 0, 0);
    if (start.getTime() <= after) start.setHours(start.getHours() + 1);
    return start.getTime();
  }
  const [hour, minute] = (trigger.time ?? "09:00").split(":").map(Number);
  for (let offset = 0; ; offset++) {
    const date = new Date(after);
    date.setHours(12, 0, 0, 0); date.setDate(date.getDate() + offset); date.setHours(hour, minute, 0, 0);
    const day = date.getDay();
    if (date.getTime() <= after || trigger.scheduleKind === "weekdays" && (day === 0 || day === 6) || trigger.scheduleKind === "weekly" && day !== (trigger.dayOfWeek ?? 1)) continue;
    return date.getTime();
  }
}
function next(row: Automation, after: number): number {
  const times = row.triggers.filter(trigger => trigger.kind === "time");
  return times.length ? Math.min(...times.map(trigger => nextAt(trigger, after))) : after + 365 * 24 * 60 * 60 * 1000;
}
function timeKey(trigger: AutomationTrigger): string {
  const kind = trigger.scheduleKind;
  if (kind === "cron") return `cron|${trigger.cron ?? ""}`;
  return kind === "hourly" ? `hourly|${trigger.minute ?? 0}` : kind === "weekly" ? `weekly|${trigger.time ?? "09:00"}|${trigger.dayOfWeek ?? 1}` : `${kind}|${trigger.time ?? "09:00"}`;
}
function timeKeys(row: AutomationUpsert): string {
  return [...new Set(row.triggers.filter(trigger => trigger.kind === "time").map(timeKey))].sort().join(",");
}
function computeNextRunAt(row: Automation, old: Automation | undefined, now: number): number | undefined {
  if (row.enabled === false || !row.triggers.some(trigger => trigger.kind === "time")) return undefined;
  if (old && old.enabled !== false && old.nextRunAt != null && timeKeys(old) === timeKeys(row)) return old.nextRunAt;
  return next(row, now);
}
function latestAt(trigger: AutomationTrigger, first: number, now: number): number {
  if (trigger.scheduleKind === "cron") return latestAt({ ...trigger, scheduleKind: "hourly", minute: 0 }, first, now);
  if (trigger.scheduleKind === "hourly") {
    const date = new Date(now);
    date.setMinutes(trigger.minute ?? 0, 0, 0);
    if (date.getTime() > now) date.setHours(date.getHours() - 1);
    return Math.max(first, date.getTime());
  }
  const [hour, minute] = (trigger.time ?? "09:00").split(":").map(Number);
  for (let offset = 0; ; offset++) {
    const date = new Date(now);
    date.setHours(12, 0, 0, 0); date.setDate(date.getDate() - offset); date.setHours(hour, minute, 0, 0);
    if (date.getTime() < first) return first;
    const day = date.getDay();
    if (date.getTime() > now || trigger.scheduleKind === "weekdays" && (day === 0 || day === 6) || trigger.scheduleKind === "weekly" && day !== (trigger.dayOfWeek ?? 1)) continue;
    return date.getTime();
  }
}
function newRun(ctx: MockContext, row: Automation, trigger: AutomationRun["trigger"], scheduledFor: number): AutomationRun {
  const run: AutomationRun = { id: crypto.randomUUID(), automationId: row.id, trigger, scheduledFor, createdAt: ctx.scheduler.now(), status: "pending", prompt: row.prompt };
  ctx.slice("automations").runs.unshift(run);
  row.lastRunAt = run.createdAt; row.lastRunStatus = run.status; row.lastRunError = null;
  return run;
}
async function launch(ctx: MockContext, row: Automation, trigger: AutomationRun["trigger"], at: number, queued?: AutomationRun): Promise<AutomationRun> {
  const run = queued ?? newRun(ctx, row, trigger, at);
  if (!queued && trigger === "event") {
    const runs = ctx.slice("automations").runs.filter(item => item.automationId === row.id && item.id !== run.id);
    if (runs.filter(item => activeEvent(ctx, item)).length >= MAX_ACTIVE_EVENT_RUNS) {
      const asked = runs.filter(item => item.status === "waiting").length + 1;
      if (asked > MAX_PENDING_EVENT_RUNS) {
        run.status = "skipped"; run.completedAt = ctx.scheduler.now();
        run.error = `max_pending_event_runs=${MAX_PENDING_EVENT_RUNS}, asked for ${asked}`;
        row.lastRunStatus = run.status; row.lastRunError = run.error;
      } else run.status = "waiting";
      publish(ctx); return structuredClone(run);
    }
  }
  if (row.enabled === false && trigger !== "manual") {
    run.status = "cancelled"; run.completedAt = ctx.scheduler.now(); row.lastRunStatus = run.status;
    publish(ctx); return structuredClone(run);
  }
  try {
    if (row.targetSessionId && targetState(ctx, row) !== "live") {
      finishRun(ctx, run, "cancelled", targetState(ctx, row) === "archived" ? RUN_TARGET_ARCHIVED : RUN_TARGET_DELETED);
      publish(ctx); return structuredClone(run);
    }
    if (row.targetSessionId) {
      observeTurns(ctx, ctx);
      const target = getSession(ctx, row.targetSessionId);
      try {
        const receipt = await turnMethods["sessions.create"]!(ctx, { projectId: target.projectId, harness: row.harness, model: row.model, modelSettings: row.modelSettings, runtimeMode: row.runtimeMode ?? "full-access", presentation: { title: row.title ?? row.name }, ...(row.fallbackModels?.length ? { fallbackModels: row.fallbackModels } : {}) }, { commandId: crypto.randomUUID() });
        const created = getSession(ctx, receipt.sessionId);
        created.session.parentSessionId = row.targetSessionId; created.session.automationId = row.id;
        created.attributes = { ...created.attributes, [RUN_ATTRIBUTES]: { "run.automation_id": row.id, "run.automation_name": row.name } };
        saveSession(ctx, created);
        run.sessionId = receipt.sessionId; run.path = "runSession"; run.status = "running"; run.startedAt = ctx.scheduler.now();
        await turnMethods["sessions.send"]!(ctx, { sessionId: receipt.sessionId, text: row.prompt }, { commandId: crypto.randomUUID() });
        ctx.slice("automations").turns.set(run.id, getSession(ctx, receipt.sessionId).runId!);
        ctx.slice("automations").reports.set(run.id, { target: row.targetSessionId, automation: { id: row.id, name: row.name } });
        row.lastSessionId = receipt.sessionId; row.lastSessionEnvironmentId = undefined;
        row.lastRunStatus = run.status; publish(ctx); return structuredClone(run);
      } catch {
        const anchor = crypto.randomUUID();
        run.sessionId = row.targetSessionId; ctx.slice("automations").anchors.set(run.id, anchor);
        run.status = "running"; run.startedAt = ctx.scheduler.now();
        if (queueAutomationMessage(ctx, row.targetSessionId, { id: row.id, name: row.name }, row.prompt, anchor)) {
          run.status = "succeeded"; run.completedAt = ctx.scheduler.now(); ctx.slice("automations").anchors.delete(run.id); noteRun(ctx, row, run);
        }
        run.path = "direct"; run.messageId = anchor;
        row.lastSessionId = row.targetSessionId; row.lastSessionEnvironmentId = undefined;
        row.lastRunStatus = run.status; publish(ctx); return structuredClone(run);
      }
    }
    const remote = /^remote:\/\/([^/]+)(\/.*)$/.exec(row.cwd);
    const env = remote?.[1], path = remote?.[2] ?? row.cwd;
    if (env) {
      const machine = ctx.slice("machines").rows.find(machine => machine.environmentId === env);
      if (!machine) ctx.fail("not_found", "unknown_environment", `Unknown environment ${env}`);
      if (machine.connection !== "connected") ctx.fail("unavailable", "environment_offline", `Environment ${env} is offline`);
    }
    const target = env ? ctx.environment(env) : ctx;
    observeTurns(ctx, target);
    run.environmentId = env;
    const project = target.slice("projects").find(project => project.cwd === path);
    if (!project) throw serverError("not_found", `Project ${row.cwd} not found`, "project_not_found");
    let cwd = row.workspaceMode === "existing" ? row.worktreeCwd!.replace(/^remote:\/\/[^/]+/, "") : path;
    let branch: string | undefined;
    if (row.workspaceMode === "worktree") {
      const create: MethodHandler<"worktrees.create"> = worktreesDomain.methods["worktrees.create"];
      branch = `automation/${row.id}-${run.id}`;
      const tree = await create(target, { projectId: project.id, branch, ...(row.worktreeBase ? { base: row.worktreeBase } : {}) }, {});
      cwd = tree.path;
    }
    const previous = row.reuseSession && !row.targetSessionId && row.workspaceMode !== "worktree" && row.lastSessionId && (row.lastSessionEnvironmentId ?? undefined) === env ? target.slice("sessions").get(row.lastSessionId) : undefined;
    let sessionId: string;
    if (previous && previous.status === "idle" && (previous.session.worktreeCwd ?? previous.session.cwd) === cwd && previous.projectId === project.id && !previous.session.inboxAsk && !previous.archived) {
      sessionId = previous.session.id;
      await turnMethods["sessions.configure"]!(target, { sessionId, harness: row.harness, model: row.model, modelSettings: row.modelSettings, runtimeMode: row.runtimeMode ?? "full-access" }, { commandId: crypto.randomUUID() });
    } else {
      const receipt = await turnMethods["sessions.create"]!(target, { projectId: project.id, worktreeCwd: cwd, autoWorktreeBranch: branch, harness: row.harness, model: row.model, modelSettings: row.modelSettings, runtimeMode: row.runtimeMode ?? "full-access", presentation: { title: row.title ?? row.name }, ...(row.agentMode ? { agentMode: row.agentMode } : {}), ...(row.mascot ? { attributes: { mascot: row.mascot } } : {}) }, { commandId: crypto.randomUUID() });
      sessionId = receipt.sessionId;
    }
    run.sessionId = sessionId;
    const assignFolder: MethodHandler<"folders.assign"> = foldersDomain.methods["folders.assign"];
    if (row.sessionFolderId) await assignFolder(target, { projectId: project.id, sessionId, folderId: row.sessionFolderId }, {});
    const saved = getSession(target, sessionId);
    saved.session.automationId = row.id;
    saveSession(target, saved);
    await turnMethods["sessions.send"]!(target, { sessionId, text: row.prompt }, { commandId: crypto.randomUUID() });
    run.status = "running"; run.startedAt = ctx.scheduler.now(); run.path = "newSession";
    row.lastSessionId = sessionId;
    row.lastSessionEnvironmentId = env;
    ctx.slice("automations").turns.set(run.id, getSession(target, sessionId).runId!);
    openSession(ctx, { sessionId, placement: "background" });
  } catch (error) {
    finishRun(ctx, run, "failed", error instanceof HostError ? error.message : String(error));
    row.lastRunError = run.error;
  }
  row.lastRunStatus = run.status; publish(ctx);
  if (!unfinished(run)) promoteWaiting(ctx);
  return structuredClone(run);
}
function scan(ctx: MockContext): void {
  promoteWaiting(ctx);
  const now = ctx.scheduler.now();
  for (const row of ctx.slice("automations").rows.values()) {
    if (row.enabled === false || row.nextRunAt === undefined || row.nextRunAt === null || row.nextRunAt > now || !row.triggers.some(trigger => trigger.kind === "time")) continue;
    const first = row.nextRunAt;
    const at = Math.max(...row.triggers.filter(trigger => trigger.kind === "time").map(trigger => latestAt(trigger, first, now)));
    if (at > first) {
      const times = row.triggers.filter(trigger => trigger.kind === "time");
      let occurrence = first, count = 0;
      while (occurrence < at && count < 100) { count++; occurrence = next(row, occurrence); }
      const last = Math.max(...times.map(trigger => latestAt(trigger, first, at - 1)));
      let capped = occurrence < at;
      if (times.length === 1 && times[0].scheduleKind !== "hourly") {
        const start = new Date(first), end = new Date(last);
        const days = Math.round((Date.UTC(end.getFullYear(), end.getMonth(), end.getDate()) - Date.UTC(start.getFullYear(), start.getMonth(), start.getDate())) / 86400000);
        const kind = times[0].scheduleKind;
        if (kind === "daily") count = days + 1;
        else if (kind === "weekly") count = Math.floor(days / 7) + 1;
        else {
          count = Math.floor((days + 1) / 7) * 5;
          for (let day = 0; day < (days + 1) % 7; day++) if ((start.getDay() + day) % 7 !== 0 && (start.getDay() + day) % 7 !== 6) count++;
        }
        capped = false;
      }
      const skipped = newRun(ctx, row, "scheduled", first);
      skipped.status = "skipped"; skipped.completedAt = now; skipped.error = "Earlier occurrences were replaced by the latest one.";
      skipped.missed = { first, last, count, capped };
    }
    row.nextRunAt = next(row, now);
    if (now - at > row.missedRunGraceMinutes * 60000 + 60000) {
      const run = newRun(ctx, row, "scheduled", at);
      run.status = "skipped"; run.completedAt = now; run.error = "Missed beyond the grace period.";
      run.missed = { first: at, last: at, count: 1, capped: false };
      row.lastRunStatus = "skipped"; publish(ctx);
    } else void launch(ctx, row, "scheduled", at);
  }
}

export function offerAutomationEvent(ctx: MockContext, automationId: string): Promise<AutomationRun> {
  return launch(ctx, definition(ctx, automationId), "event", ctx.scheduler.now());
}
function promoteWaiting(ctx: MockContext): void {
  const state = ctx.slice("automations");
  for (const run of [...state.runs].reverse()) {
    if (run.status !== "waiting") continue;
    const row = state.rows.get(run.automationId);
    if (!row) continue;
    if (row.enabled === false) { run.status = "cancelled"; run.completedAt = ctx.scheduler.now(); publish(ctx); continue; }
    if (state.runs.filter(item => item.automationId === row.id && activeEvent(ctx, item)).length >= MAX_ACTIVE_EVENT_RUNS) continue;
    run.status = "pending";
    void launch(ctx, row, "event", run.scheduledFor, run);
  }
}
function reminders(ctx: MockContext): void {
  const now = ctx.scheduler.now();
  for (const reminder of ctx.slice("automations").reminders.values()) {
    if (reminder.dueAt > now || reminder.firedAt != null) continue;
    reminder.firedAt = now;
    notify(ctx, { id: `reminder:${reminder.sessionId}:${reminder.dueAt}`, kind: "reminder", category: "reminders", sessionId: reminder.sessionId,
      projectId: `local:${reminder.cwd}`, title: reminder.title || reminder.harness, body: "Reminder: continue this conversation.", createdAt: now });
  }
}
/** The turn `runId` is the run's own: its recorded turn, or the turn its queued message became. */
function settles(ctx: MockContext, target: MockContext, run: AutomationRun, runId: string): boolean {
  const anchor = ctx.slice("automations").anchors.get(run.id);
  if (anchor === undefined) return ctx.slice("automations").turns.get(run.id) === runId;
  return (target.slice("sessions").get(run.sessionId!)?.session.blocks ?? []).some(block => isKnownBlock(block) && block.role === "user" && block.id === anchor && block.turn?.runId === runId);
}
/** BE automations store.rs: the user discarded the queued message a targeted run sent, which cancels the run. */
function cancelDiscarded(ctx: MockContext, sessionId: string, queueId: string): void {
  const state = ctx.slice("automations");
  const run = state.runs.find(item => item.status === "running" && item.sessionId === sessionId && state.anchors.get(item.id) === queueId);
  if (!run) return;
  run.status = "cancelled"; run.completedAt = ctx.scheduler.now(); run.error = "The queued automation message was removed before it ran.";
  state.anchors.delete(run.id);
  const row = state.rows.get(run.automationId);
  if (row) { row.lastRunStatus = run.status; row.lastRunError = run.error; }
  publish(ctx);
  promoteWaiting(ctx);
}
function observeTurns(ctx: MockContext, target: MockContext) {
  const observed = ctx.slice("automations").observed;
  if (observed.has(target.env)) return;
  observed.add(target.env);
  onTurnEvent(target, event => {
    if (event.kind === "discarded") { cancelDiscarded(ctx, event.sessionId, event.runId); return; }
    if (!["settled", "failed", "stopped"].includes(event.kind)) return;
    for (const run of ctx.slice("automations").runs) {
      if (run.status !== "running" || (run.environmentId ?? undefined) !== target.env || run.sessionId !== event.sessionId || !settles(ctx, target, run, event.runId)) continue;
      finishRun(ctx, run, event.kind === "settled" ? "succeeded" : event.kind === "stopped" ? "cancelled" : "failed", event.kind === "failed" ? "Mock turn failed" : null);
      ctx.slice("automations").turns.delete(run.id); ctx.slice("automations").anchors.delete(run.id);
      const report = ctx.slice("automations").reports.get(run.id);
      ctx.slice("automations").reports.delete(run.id);
      if (report && event.kind === "settled" && ctx.slice("sessions").has(report.target)) {
        const reply = (getSession(target, event.sessionId).session.blocks ?? []).filter(isKnownBlock).reverse().find(block => block.role === "assistant");
        const text = reply?.role === "assistant" ? reply.text.trim() : "";
        queueAutomationMessage(ctx, report.target, report.automation, text || "Finished with nothing to report", crypto.randomUUID());
      }
      const row = ctx.slice("automations").rows.get(run.automationId);
      if (row?.lastSessionId === event.sessionId && (row.lastSessionEnvironmentId ?? undefined) === target.env) { row.lastRunStatus = run.status; row.lastRunError = run.error; }
      publish(ctx);
      promoteWaiting(ctx);
    }
  });
}
export const automationsDomain = {
  createSlice: (scenario, _workspace, world = localWorld(scenario)) => ({ automations: { rows: new Map(structuredClone(fixtures[scenario].rows).map(row => [row.id, { ...row, cwd: world.projects[0]!.cwd }])), runs: structuredClone(fixtures[scenario].runs), reminders: new Map(structuredClone(fixtures[scenario].reminders).map(row => [row.sessionId, { ...row, cwd: world.projects[0]!.cwd }])), turns: new Map(), anchors: new Map(), reports: new Map(), observed: new Set(), revision: 0, lostAt: new Map(), seen: new Map() } }),
  initialize(ctx) {
    for (const row of ctx.slice("automations").rows.values()) {
      const nextRunAt = computeNextRunAt(row, undefined, ctx.scheduler.now());
      if (nextRunAt === undefined) delete row.nextRunAt; else row.nextRunAt = nextRunAt;
      describe(ctx, row);
    }
    observeTurns(ctx, ctx);
    const tick = () => { scan(ctx); ctx.scheduler.setTimeout(tick, 30000); };
    const remind = () => { reminders(ctx); ctx.scheduler.setTimeout(remind, 5000); };
    ctx.scheduler.setTimeout(tick, 0); ctx.scheduler.setTimeout(remind, 0);
  },
  methods: {
    "automations.upsert": (ctx, params) => {
      const { automation, mustExist } = params;
      validate(ctx, automation);
      const app = appOf(ctx, params);
      validateTarget(ctx, automation, app);
      const old = ctx.slice("automations").rows.get(automation.id);
      if (mustExist && !old) throw serverError("not_found", `Automation ${automation.id} not found`, "automation_not_found");
      if (!old) checkLimit("max_automations", MAX_AUTOMATIONS, [...ctx.slice("automations").rows.values()].filter(saved => saved.app === app).length + 1);
      const row: Automation = { ...old, ...structuredClone(automation), app, name: automation.name.trim(), triggerEvent: automation.triggerEvent?.trim(),
        worktreeCwd: automation.workspaceMode === "existing" ? automation.worktreeCwd : "", createdAt: old?.createdAt ?? ctx.scheduler.now(), updatedAt: ctx.scheduler.now() };
      for (const key of OPTIONAL_DEFINITION) if (!automation[key]) delete row[key];
      if (row.enabled !== false || old?.enabled !== false) delete row.pauseCause;
      if (row.enabled !== false && old?.enabled === false) row.failedInARow = 0;
      const nextRunAt = computeNextRunAt(row, old, ctx.scheduler.now());
      if (nextRunAt === undefined) delete row.nextRunAt; else row.nextRunAt = nextRunAt;
      row.triggers = row.triggers.map(trigger => ({ ...trigger, id: trigger.id || crypto.randomUUID(), event: trigger.event?.trim(), repos: trigger.repos?.map(repo => repo.trim()).filter(Boolean), actor: trigger.actor?.trim() || "anyone", labels: trigger.labels?.map(label => label.trim()).filter(Boolean) ?? [], ignoreBots: trigger.ignoreBots ?? false, ignoreDrafts: trigger.ignoreDrafts ?? false }));
      ctx.slice("automations").rows.set(row.id, row); publish(ctx); promoteWaiting(ctx); return row;
    },
    "automations.delete": (ctx, { id }) => { ctx.slice("automations").rows.delete(id); ctx.slice("automations").runs = ctx.slice("automations").runs.filter(run => run.automationId !== id); publish(ctx); return { ok: true }; },
    "automations.links": (ctx, params) => {
      const app = appOf(ctx, params);
      const root = ctx.slice("sessions").get(params.sessionId);
      if (!root || root.app !== app) return [];
      const rows = [...ctx.slice("automations").rows.values()].filter(row => row.app === app);
      return subtree(ctx, params.sessionId).flatMap(sessionId => {
        const link = (row: Automation, relation: "delivers" | "created" | "started") => ({ automationId: row.id, name: row.name, enabled: row.enabled !== false, sessionId, relation, ...(row.failure ? { failure: row.failure } : {}) });
        const started = rows.find(row => row.id === ctx.slice("sessions").get(sessionId)?.session.automationId);
        return [
          ...rows.flatMap(row => [
            ...(row.targetSessionId === sessionId ? [link(row, "delivers")] : []),
            ...(row.creatorSessionId === sessionId ? [link(row, "created")] : []),
          ]),
          ...(started ? [link(started, "started")] : []),
        ];
      });
    },
    "automations.grant": (ctx, params) => {
      const app = appOf(ctx, params);
      const row = ctx.slice("automations").rows.get(params.id);
      if (!row || row.app !== app) throw serverError("not_found", `Automation ${params.id} not found`, "automation_not_found");
      const session = ctx.slice("sessions").get(params.sessionId);
      if (!session || session.app !== app) throw serverError("not_found", `Session ${params.sessionId} not found`);
      if (session.session.automationId || session.session.parentSessionId) throw serverError("bad_request", "Only a session the user started can manage an automation: an automation or another session started this one.", "automation_grant_refused");
      return { ok: true };
    },
    "automations.runs.list": (ctx, { id }) => {
      let finished = 0;
      return ctx.slice("automations").runs
        .filter(run => run.automationId === id && (unfinished(run) || ++finished <= FINISHED_HISTORY))
        .map(({ prompt: _prompt, ...run }) => {
          if (!run.sessionId || run.environmentId) return run;
          const session = ctx.slice("sessions").get(run.sessionId);
          return { ...run, session: session
            ? { sessionId: run.sessionId, title: session.session.title, state: session.archived ? "archived" as const : "live" as const, ...(session.archivedBy ? { archivedBy: session.archivedBy } : {}) }
            : { sessionId: run.sessionId, title: run.session?.title, state: "deleted" as const } };
        });
    },
    "automations.runNow": (ctx, { id }) => {
      const row = definition(ctx, id), state = targetState(ctx, row);
      if (state === "archived" || state === "deleted") throw targetLost(state === "archived" ? TARGET_ARCHIVED : TARGET_DELETED);
      return launch(ctx, row, "manual", ctx.scheduler.now());
    },
    "automations.dismissFailure": (ctx, params) => {
      const row = ctx.slice("automations").rows.get(params.id);
      if (!row || row.app !== appOf(ctx, params)) throw serverError("not_found", `Automation ${params.id} not found`, "automation_not_found");
      if (row.failure?.runId === params.runId) { delete row.failure; publish(ctx); }
      return { ok: true };
    },
    "automations.markIssueSeen": (ctx, params) => {
      const row = ctx.slice("automations").rows.get(params.id);
      if (!row || row.app !== appOf(ctx, params)) throw serverError("not_found", `Automation ${params.id} not found`, "automation_not_found");
      const seen = ctx.slice("automations").seen;
      if ((seen.get(row.id) ?? -Infinity) < params.at) { seen.set(row.id, params.at); publish(ctx); }
      return { ok: true };
    },
    "reminders.list": ctx => [...ctx.slice("automations").reminders.values()].sort((a, b) => a.dueAt - b.dueAt),
    "reminders.set": (ctx, { sessionId, dueAt }) => {
      const max = Date.UTC(10000, 0, 1) - 1;
      checkLimit("reminder_due_at_ms", max, dueAt);
      if (dueAt <= ctx.scheduler.now()) throw serverError("bad_request", "The reminder must be in the future.");
      const host = getSession(ctx, sessionId), session = host.session;
      if (session.inboxAsk || !(session.blocks ?? []).filter(isKnownBlock).some(block => block.role === "user" && !block.draft)) throw serverError("bad_request", "Send and save a conversation before setting a reminder.");
      ctx.slice("automations").reminders.set(sessionId, { sessionId, dueAt, title: session.title, harness: session.harness, cwd: session.cwd });
      return { ok: true };
    },
    "reminders.clear": (ctx, { sessionId, expectedDueAt }) => {
      const row = ctx.slice("automations").reminders.get(sessionId);
      if (row && (expectedDueAt == null || row.dueAt === expectedDueAt)) ctx.slice("automations").reminders.delete(sessionId);
      return { ok: true };
    },
  },
  topics: { automations: (ctx, _params, sink) => { sink.snapshot([...ctx.slice("automations").rows.values()], String(ctx.slice("automations").revision)); return { close() {} }; } },
} satisfies MockDomain;
