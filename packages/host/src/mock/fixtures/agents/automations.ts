import type { AgentMessage, Automation, AutomationRun, HostSession, SessionReminder } from "@minicode/protocol";
import { WORLD } from "../../world";
import { wire } from "../../wire";
import { T } from "./sessions";

const home = WORLD.demo[0]!;
const daily = { kind: "time", event: "", scheduleKind: "daily", time: "09:00", minute: 0, dayOfWeek: 1 } as const;
const base = {
  app: "minicode", prompt: "Look over the overnight changes and report what needs me.", harness: "claude", model: "claude:opus-5-5",
  cwd: home.cwd, workspaceMode: "current", scheduleKind: "daily", time: "09:00", minute: 0, dayOfWeek: 1, triggerKind: "time",
  missedRunGraceMinutes: 720, createdAt: T, updatedAt: T, reuseSession: false, enabled: true,
} as const;

function automation(id: string, name: string, fields: Partial<Automation>): Automation {
  return wire("Automation", { ...base, id, name, triggers: [{ ...daily, id: `${id}-daily` }], ...fields });
}

function plain(id: string, title: string, createdAt: number, fields: Partial<HostSession>, blocks: NonNullable<HostSession["session"]["blocks"]>, session: Partial<HostSession["session"]> = {}): HostSession {
  return wire("HostSession", {
    app: "minicode", projectId: home.id, revision: 1, status: "idle", createdAt, updatedAt: createdAt + 1000, seenAt: createdAt + 1000, ...fields,
    session: { id, cwd: home.cwd, harness: "claude", model: "claude:opus-5-5", modelSettings: {}, runtimeMode: "supervised", title, blocks, ...session },
  });
}

const result: AgentMessage = {
  version: 1, kind: "outcome", status: "settled", from: "auto-run-triage", to: "auto-release",
  body: "Two flaky tests failed overnight; both pass on retry. Nothing else needs you.", automation: { id: "nightly-triage", name: "Nightly triage" },
};
const direct: AgentMessage = {
  version: 1, kind: "message", from: "auto-release", to: "auto-release",
  body: "Summarise yesterday's merged pull requests.", automation: { id: "morning-brief", name: "Morning brief" },
};
const automationActor = (automationId: string) => ({ kind: "automation" as const, automationId });

export const sessions = [
  plain("auto-release", "Release prep", T - 90000, {}, [
    { id: "auto-release-ask", role: "user", text: "Keep this session for the release checklist.", turn: { runId: "auto-release-1", state: "settled" }, startedAt: T - 90000, durationMs: 2000 },
    { id: "auto-release-ok", role: "assistant", text: "I'll keep the release checklist here." },
    { id: "auto-release-result", role: "user", text: result.body, agentMessages: [result], actor: automationActor("nightly-triage"), turn: { runId: "auto-release-2", state: "settled", provenance: { initiatedBy: automationActor("nightly-triage"), exchangeId: "auto-release-result" } }, startedAt: T - 60000, durationMs: 3000 },
    { id: "auto-release-result-reply", role: "assistant", text: "Noted: two flaky tests, both green on retry." },
    { id: "auto-release-direct", role: "user", text: direct.body, agentMessages: [direct], actor: automationActor("morning-brief"), turn: { runId: "auto-release-3", state: "settled", provenance: { initiatedBy: automationActor("morning-brief"), exchangeId: "auto-release-direct" } }, startedAt: T - 30000, durationMs: 4000 },
    { id: "auto-release-direct-reply", role: "assistant", text: "Yesterday three pull requests merged: the login fix, the docs update and the dependency bump." },
  ]),
  plain("auto-archived", "Changelog drafts", T - 80000, { archived: true, archivedAt: T - 20000, archivedBy: { kind: "daemon" } }, [
    { id: "auto-archived-ask", role: "user", text: "Draft the changelog here as releases land.", turn: { runId: "auto-archived-1", state: "settled" }, startedAt: T - 80000, durationMs: 2000 },
    { id: "auto-archived-ok", role: "assistant", text: "I'll draft each release's changelog in this session." },
  ]),
  plain("auto-mention", "Changelog questions", T - 50000, {}, [
    { id: "auto-mention-ask", role: "user", text: "Why did [@@Nightly triage](automation:nightly-triage) fail three times in a row?", turn: { runId: "auto-mention-1", state: "settled" }, startedAt: T - 50000, durationMs: 3000 },
    { id: "auto-mention-answer", role: "assistant", text: "Each run hit an overloaded model, and every fallback refused the turn." },
  ], { harness: "opencode", model: "opencode:glm-5" }),
  plain("auto-mention-gone", "Standup notes", T - 40000, {}, [
    { id: "auto-mention-gone-ask", role: "user", text: "What did [@@Standup summary](automation:standup-summary) check before standup?", turn: { runId: "auto-mention-gone-1", state: "settled" }, startedAt: T - 40000, durationMs: 3000 },
    { id: "auto-mention-gone-answer", role: "assistant", text: "It read the open pull requests and yesterday's failing checks." },
  ]),
  plain("auto-run-deploy", "Deploy check", T - 10000, { status: "running", runId: "auto-run-deploy-1" }, [
    { id: "auto-run-deploy-ask", role: "user", text: "Check that the staging deploy is healthy and roll back if it is not.", actor: automationActor("deploy-check"), turn: { runId: "auto-run-deploy-1", state: "running" }, startedAt: T - 10000 },
    { id: "auto-run-deploy-rollback", role: "tool", title: "kubectl rollout undo deployment/web", kind: "execute", callId: "call-auto-run-deploy", status: "running", approval: { requestId: "auto-run-deploy/approval" }, preview: { kind: "shell" } },
  ], { parentSessionId: "auto-release", automationId: "deploy-check", busy: true }),
  plain("auto-release-notes", "Release notes", T - 88000, {}, [
    { id: "auto-release-notes-ask", role: "user", text: "Collect the release notes as changes land.", turn: { runId: "auto-release-notes-1", state: "settled" }, startedAt: T - 88000, durationMs: 2000 },
    { id: "auto-release-notes-ok", role: "assistant", text: "I'll collect them here." },
  ], { parentSessionId: "auto-release" }),
  plain("auto-run-triage", "Nightly triage", T - 62000, {}, [
    { id: "auto-run-triage-ask", role: "user", text: base.prompt, actor: automationActor("nightly-triage"), turn: { runId: "auto-run-triage-1", state: "settled" }, startedAt: T - 62000, durationMs: 1500 },
    { id: "auto-run-triage-answer", role: "assistant", text: result.body },
  ], { parentSessionId: "auto-release", automationId: "nightly-triage" }),
].map(session => session.session.automationId ? { ...session, attributes: { "module:automations": { "run.automation_id": session.session.automationId, "run.automation_name": session.session.title } } } : session);

export const rows = [
  automation("nightly-triage", "Nightly triage", {
    targetSessionId: "auto-release", failure: { runId: "triage-failed", at: T - 5000, reason: "The model was overloaded and every fallback model refused the turn.", sessionId: "auto-run-triage" },
  }),
  automation("build-watch", "Build watch", {
    targetSessionId: "auto-release", failure: { runId: "build-failed", at: T - 6000, reason: "The build script exited with code 2 before the turn ended." },
  }),
  automation("morning-brief", "Morning brief", { targetSessionId: "auto-release" }),
  automation("deploy-check", "Deploy check", { targetSessionId: "auto-release", runtimeMode: "supervised" }),
  automation("deps-upkeep", "Dependency upkeep", {
    targetSessionId: "auto-gone", targetSession: { sessionId: "auto-gone", title: "Dependency bumps", state: "deleted" }, enabled: false, pauseCause: "targetLost",
  }),
  automation("changelog", "Changelog writer", { targetSessionId: "auto-archived", enabled: false, pauseCause: "targetLost" }),
  automation("flaky-tests", "Flaky test hunt", {
    enabled: false, pauseCause: "repeatedFailures", failure: { runId: "flaky-3", at: T - 7000, reason: "The harness exited before the turn ended." },
  }),
  automation("weekly-audit", "Weekly audit", { targetSessionId: "auto-release", enabled: false, pauseCause: "targetLost" }),
  automation("lint-sweep", "Lint sweep", { enabled: false }),
  automation("notes-digest", "Notes digest", { targetSessionId: "auto-release-notes" }),
  automation("pr-review", "Review requests", {
    triggerKind: "github", triggerEvent: "review_requested", triggers: [{ id: "pr-review-gh", kind: "github", event: "review_requested", scheduleKind: "daily", repos: [], labels: [], actor: "anyone" }],
  }),
];

const run = (id: string, at: number, fields: Partial<AutomationRun>): AutomationRun =>
  wire("AutomationRun", { id, automationId: "nightly-triage", trigger: "scheduled", scheduledFor: at, createdAt: at, startedAt: at, completedAt: at + 90000, status: "succeeded", ...fields });

export const runs = [
  run("triage-failed", T - 8000, { status: "failed", error: "The model was overloaded and every fallback model refused the turn.", sessionId: "auto-run-triage", path: "runSession" }),
  run("triage-run-session", T - 62000, { sessionId: "auto-run-triage", path: "runSession" }),
  run("triage-direct", T - 30000, { trigger: "manual", sessionId: "auto-release", path: "direct", messageId: "auto-release-direct" }),
  run("triage-gone", T - 170000, { sessionId: "auto-deleted-run", path: "runSession", session: { sessionId: "auto-deleted-run", title: "Nightly triage", state: "deleted" } }),
  run("triage-new-chat", T - 260000, { sessionId: "auto-archived", path: "newSession" }),
  run("triage-missed", T - 350000, { status: "skipped", startedAt: undefined, completedAt: undefined, error: "Missed 2 runs beyond the grace period (first Nov 13, 2026, 9:00 AM, last Nov 14, 2026, 9:00 AM).", missed: { count: 2, capped: false, first: T - 440000, last: T - 350000 } }),
];

export const reminders: SessionReminder[] = [];
