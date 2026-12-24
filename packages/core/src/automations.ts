import { host } from "@minicode/host";
import type { AgentModeSetting, Automation as WireAutomation, FallbackModel, AutomationRun as WireRun, EndReason, LinkedWorkItem, MissedRuns, TurnFallback } from "@minicode/protocol";

import type { MachineSubscribe } from "./environments";
import { HARNESSES, type AccessMode, type HarnessId } from "./labels";
import { projectName } from "./paths";
import { formatClockText, formatDayTime, type ClockFormat } from "./time";

type RuntimeMode = AccessMode;


export type AutomationWorkspaceMode = "current" | "worktree" | "existing";
export type AutomationScheduleKind = "hourly" | "daily" | "weekdays" | "weekly" | "cron";
export type AutomationTriggerKind =
  "time" | "github" | "gitlab";

export type AutomationTrigger = {
  id: string;
  kind: string;
  event: string;
  scheduleKind: AutomationScheduleKind;
  minute: number;
  time: string;
  dayOfWeek: number;
  cron?: string;
  repos: string[];
  repo: string;
  branch: string;
  actor: string;
  labels: string[];
  ignoreBots: boolean;
  ignoreDrafts: boolean;
};

export const AUTOMATION_EVENTS: Record<"github" | "gitlab", readonly { event: string; label: string }[]> = {
  github: [
    { event: "pull_request_opened", label: "Pull request opened" },
    { event: "draft_opened", label: "Draft pull request opened" },
    { event: "issue_opened", label: "Issue opened" },
    { event: "review_requested", label: "Review requested from me" },
    { event: "assigned_to_me", label: "Assigned to me" },
  ],
  gitlab: [
    { event: "merge_request_opened", label: "Merge request opened" },
    { event: "issue_opened", label: "Issue opened" },
    { event: "assigned_to_me", label: "Assigned to me" },
  ],
};

/** The lines an event trigger shows for the filters it narrows by; none for a time trigger or a trigger with only defaults. */
export function automationFilterLabels(trigger: Pick<AutomationTrigger, "kind" | "actor" | "labels" | "ignoreBots" | "ignoreDrafts">): string[] {
  if (trigger.kind === "time") return [];
  const author = trigger.actor.trim();
  return [
    ...(author && author !== "anyone" ? [`Author ${author}`] : []),
    ...(trigger.labels.length > 0 ? [`Labels ${trigger.labels.join(", ")}`] : []),
    ...(trigger.ignoreBots ? ["Ignores bots"] : []),
    ...(trigger.ignoreDrafts ? ["Ignores drafts"] : []),
  ];
}

export type AutomationRunStatus =
  | "pending"
  | "waiting"
  | "running"
  | "succeeded"
  | "failed"
  | "skipped"
  | "cancelled"
  | "interrupted"
  | "unknown";

export type Automation = {
  id: string;
  name: string;
  prompt: string;
  harness: HarnessId;
  model: string;
  modelSettings?: Record<string, string>;
  cwd: string;
  workspaceMode: AutomationWorkspaceMode;
  worktreeCwd?: string;
  sessionFolderId?: string;
  reuseSession: boolean;
  runtimeMode: RuntimeMode;
  triggerKind: string;
  triggerEvent: string;
  scheduleKind: AutomationScheduleKind;
  minute: number;
  time: string;
  dayOfWeek: number;
  cron?: string;
  triggers: AutomationTrigger[];
  missedRunGraceMinutes: number;
  enabled: boolean;
  fallbackModels?: FallbackModel[];
  nextRunAt?: number;
  lastRunAt?: number;
  lastRunStatus?: AutomationRunStatus;
  lastRunError?: string;
  lastSessionId?: string;
  /** The connected machine `lastSessionId` is on; absent for a session on the daemon itself. */
  lastSessionEnvironmentId?: string | null;
  /** The session every run sends its prompt to instead of starting one (backend D352). */
  targetSessionId?: string;
  /** Options only an agent sets; the apps send them back unchanged. */
  worktreeBase?: string;
  title?: string;
  agentMode?: AgentModeSetting;
  mascot?: string;
  creatorSessionId?: string;
  status?: WireAutomation["status"];
  pauseCause?: WireAutomation["pauseCause"];
  failure?: WireAutomation["failure"];
  targetSession?: WireAutomation["targetSession"];
  createdAt: number;
  updatedAt: number;
};

export type AutomationUpsert = Omit<
  Automation,
  | "lastRunAt"
  | "lastRunStatus"
  | "lastRunError"
  | "lastSessionId"
  | "lastSessionEnvironmentId"
  | "createdAt"
  | "updatedAt"
>;

export type AutomationRunTrigger = "scheduled" | "manual" | "event" | "unknown";

export type AutomationRun = {
  id: string;
  automationId: string;
  trigger: AutomationRunTrigger;
  scheduledFor: number;
  createdAt: number;
  startedAt?: number;
  completedAt?: number;
  status: AutomationRunStatus;
  sessionId?: string;
  /** The connected machine the run's session is on; absent for the daemon itself. */
  environmentId?: string | null;
  error?: string;
  eventKey?: string;
  eventKind?: string;
  event?: string;
  prompt?: string;
  /** The pull request, merge request or issue an event run works on. */
  linkedWorkItem?: LinkedWorkItem | null;
  /** The occurrences a skipped run stands for. */
  missed?: MissedRuns | null;
  /** Each switch to a fallback model the run went through, in order. */
  fallbacks?: TurnFallback[];
  path?: WireRun["path"];
  session?: WireRun["session"];
  messageId?: WireRun["messageId"];
};

/**
 * What a run's fallbacks say (model-fallback plan D398): the model that finished it and why the
 * model before it couldn't, or `undefined` when it ran on its own model.
 */
export function automationRunFallbackLine(run: Pick<AutomationRun, "fallbacks">): string | undefined {
  const fallbacks = run.fallbacks ?? [];
  const last = fallbacks[fallbacks.length - 1];
  if (!last) return undefined;
  if (last.from.harness === last.to.harness && last.from.id === last.to.id) {
    return `Retried on ${last.to.name} after a connection timeout`;
  }
  return `Ran on ${last.to.name} · ${last.from.name} ${fallbackReasonText(last.reason)}`;
}

/** A fallback reason as words after the model that hit it. */
export function fallbackReasonText(reason: TurnFallback["reason"]): string {
  switch (reason) {
    case "overloaded": return "overloaded";
    case "unreachable": return "unreachable";
    case "rateLimited": return "rate limited";
    case "usageLimit": return "out of usage";
    case "modelUnavailable": return "unavailable";
    case "signIn": return "signed out";
    case "billing": return "refused by billing";
    case "notInstalled": return "not installed";
    default: return "couldn't answer";
  }
}

export function formatAutomationRunAt(at: number, now: number, clock: ClockFormat): string {
  if (!Number.isFinite(at) || at <= 0) return "—";
  return formatDayTime(at, now, clock);
}

export function formatAutomationRunDuration(
  run: Pick<
    AutomationRun,
    "status" | "createdAt" | "startedAt" | "completedAt"
  >,
  now = Date.now(),
): string {
  const live = run.status === "pending" || run.status === "running";
  const start =
    run.startedAt ?? (run.status === "pending" ? undefined : run.createdAt);
  const end = run.completedAt ?? (live && start ? now : undefined);
  if (!start || end == null || end < start) return "—";
  const minutes = Math.floor((end - start) / 60_000);
  if (minutes < 1) return "< 1m";
  if (minutes < 60) return `${minutes}m`;
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  return rest ? `${hours}h ${rest}m` : `${hours}h`;
}

export type AutomationDraft = {
  id?: string;
  name: string;
  prompt: string;
  harness: HarnessId;
  model: string;
  modelSettings: Record<string, string>;
  cwd: string;
  workspaceMode: AutomationWorkspaceMode;
  worktreeCwd: string;
  sessionFolderId: string;
  reuseSession: boolean;
  runtimeMode: RuntimeMode;
  triggerKind: string;
  triggerEvent: string;
  scheduleKind: AutomationScheduleKind;
  minute: number;
  time: string;
  dayOfWeek: number;
  cron?: string;
  triggers: AutomationTrigger[];
  missedRunGraceMinutes: number;
  enabled: boolean;
  fallbackModels?: FallbackModel[];
  targetSessionId?: string;
  worktreeBase?: string;
  title?: string;
  agentMode?: AgentModeSetting;
  mascot?: string;
  creatorSessionId?: string;
};

export const AUTOMATION_WEEKDAYS = [
  "Sunday",
  "Monday",
  "Tuesday",
  "Wednesday",
  "Thursday",
  "Friday",
  "Saturday",
] as const;

export function isScheduleKind(value: string): value is AutomationScheduleKind {
  return (
    value === "hourly" ||
    value === "daily" ||
    value === "weekdays" ||
    value === "weekly" ||
    value === "cron"
  );
}

export function createAutomationTrigger(
  kind: string,
  event: string,
  extras: Partial<AutomationTrigger> = {},
): AutomationTrigger {
  return {
    id: extras.id ?? crypto.randomUUID(),
    kind,
    event,
    scheduleKind:
      extras.scheduleKind ??
      (kind === "time" && isScheduleKind(event) ? event : "weekdays"),
    minute: extras.minute ?? 0,
    time: extras.time ?? "09:00",
    dayOfWeek: extras.dayOfWeek ?? 1,
    ...(extras.cron === undefined ? {} : { cron: extras.cron }),
    repos: extras.repos ?? [],
    repo: extras.repo ?? "",
    branch: extras.branch ?? "",
    actor: extras.actor ?? "anyone",
    labels: extras.labels ?? [],
    ignoreBots: extras.ignoreBots ?? false,
    ignoreDrafts: extras.ignoreDrafts ?? false,
  };
}

export function applyTriggers(
  draft: AutomationDraft,
  triggers: AutomationTrigger[],
): AutomationDraft {
  const primary =
    triggers.find((trigger) => trigger.kind === "time") ?? triggers[0];
  return {
    ...draft,
    triggers,
    triggerKind: primary?.kind ?? "time",
    triggerEvent: primary?.event ?? "",
    scheduleKind: primary?.scheduleKind ?? "weekdays",
    minute: primary?.minute ?? 0,
    time: primary?.time ?? "09:00",
    dayOfWeek: primary?.dayOfWeek ?? 1,
    cron: primary?.cron,
  };
}

export function automationScheduleLabel(
  automation: Pick<
    Automation,
    "scheduleKind" | "minute" | "time" | "dayOfWeek" | "cron"
  >,
  clock: ClockFormat,
): string {
  if (automation.scheduleKind === "cron") return `Cron ${automation.cron ?? ""}`.trim();
  const time = formatClockText(automation.time, clock);
  if (automation.scheduleKind === "hourly") {
    return `Hourly at :${String(automation.minute).padStart(2, "0")}`;
  }
  if (automation.scheduleKind === "daily") return `Daily at ${time}`;
  if (automation.scheduleKind === "weekdays") return `Weekdays at ${time}`;
  return `${AUTOMATION_WEEKDAYS[automation.dayOfWeek] ?? "Weekly"} at ${time}`;
}

const FORGE_TITLES: Record<"github" | "gitlab", string> = { github: "GitHub", gitlab: "GitLab" };

export function automationTriggerLabel(
  trigger: Pick<AutomationTrigger, "kind" | "event" | "scheduleKind" | "minute" | "time" | "dayOfWeek" | "cron">,
  clock: ClockFormat,
): string {
  if (trigger.kind === "time") return automationScheduleLabel(trigger, clock);
  if (trigger.kind === "github" || trigger.kind === "gitlab") {
    return AUTOMATION_EVENTS[trigger.kind].find(item => item.event === trigger.event)?.label ?? `${FORGE_TITLES[trigger.kind]} ${trigger.event}`.trim();
  }
  return trigger.kind === "unknown" || !trigger.kind ? "Unsupported trigger" : `Unsupported trigger: ${trigger.kind}`;
}

export function automationScopeLabels(trigger: Pick<AutomationTrigger, "kind" | "repos" | "repo" | "branch">): string[] {
  if (trigger.kind === "time") return [];
  const repos = [...new Set([...trigger.repos, trigger.repo].map(repo => repo.trim()).filter(Boolean))];
  const branch = trigger.branch.trim();
  return [
    ...(repos.length ? [`${repos.length === 1 ? "Repository" : "Repositories"} ${repos.join(", ")}`] : []),
    ...(branch ? [`Branch ${branch}`] : []),
  ];
}

export function newAutomationDraft(
  cwd: string,
  harness: HarnessId,
  model: string,
): AutomationDraft {
  return {
    name: "",
    prompt: "",
    harness,
    model,
    modelSettings: {},
    cwd,
    workspaceMode: "current",
    worktreeCwd: "",
    sessionFolderId: "",
    reuseSession: false,
    runtimeMode: "full-access",
    triggerKind: "time",
    triggerEvent: "",
    scheduleKind: "weekdays",
    minute: 0,
    time: "09:00",
    dayOfWeek: 1,
    triggers: [],
    missedRunGraceMinutes: 720,
    enabled: true,
  };
}


export function draftFromAutomation(automation: Automation): AutomationDraft {
  return {
    id: automation.id,
    name: automation.name,
    prompt: automation.prompt,
    harness: automation.harness,
    model: automation.model,
    modelSettings: automation.modelSettings ?? {},
    cwd: automation.cwd,
    workspaceMode: automation.workspaceMode,
    worktreeCwd: automation.worktreeCwd ?? "",
    sessionFolderId: automation.sessionFolderId ?? "",
    reuseSession: automation.reuseSession,
    runtimeMode: automation.runtimeMode,
    triggerKind: automation.triggerKind,
    triggerEvent: automation.triggerEvent,
    scheduleKind: automation.scheduleKind,
    minute: automation.minute,
    time: automation.time,
    dayOfWeek: automation.dayOfWeek,
    ...(automation.cron === undefined ? {} : { cron: automation.cron }),
    triggers: automation.triggers,
    missedRunGraceMinutes: automation.missedRunGraceMinutes,
    enabled: automation.enabled,
    ...(automation.fallbackModels ? { fallbackModels: automation.fallbackModels } : {}),
    ...(automation.targetSessionId ? { targetSessionId: automation.targetSessionId } : {}),
    ...(automation.worktreeBase ? { worktreeBase: automation.worktreeBase } : {}),
    ...(automation.title ? { title: automation.title } : {}),
    ...(automation.agentMode ? { agentMode: automation.agentMode } : {}),
    ...(automation.mascot ? { mascot: automation.mascot } : {}),
    ...(automation.creatorSessionId ? { creatorSessionId: automation.creatorSessionId } : {}),
  };
}

/** The draft with its runs going to a new session: `workspaceMode` stays what a target required. */
export function withoutTarget(draft: AutomationDraft): AutomationDraft {
  const { targetSessionId: _target, ...rest } = draft;
  return rest;
}


export function viewAutomation(row: WireAutomation): Automation {
  if (!HARNESSES.includes(row.harness as HarnessId) ||
      row.workspaceMode === "unknown" || row.runtimeMode === "unknown" || row.scheduleKind === "unknown" || row.triggers.some(trigger => trigger.scheduleKind === "unknown"))
    throw new Error(`Unsupported automation settings for ${row.id}`);
  return {
    ...row, harness: row.harness as HarnessId, workspaceMode: row.workspaceMode, runtimeMode: row.runtimeMode ?? "full-access", scheduleKind: row.scheduleKind, cron: row.cron ?? undefined,
    enabled: row.enabled ?? true, fallbackModels: row.fallbackModels ?? undefined, reuseSession: row.reuseSession ?? false, triggerKind: row.triggerKind ?? "time", triggerEvent: row.triggerEvent ?? "",
    nextRunAt: row.nextRunAt ?? undefined, lastRunAt: row.lastRunAt ?? undefined, lastRunStatus: row.lastRunStatus ?? undefined, lastRunError: row.lastRunError ?? undefined, lastSessionId: row.lastSessionId ?? undefined, targetSessionId: row.targetSessionId ?? undefined,
    worktreeBase: row.worktreeBase ?? undefined, title: row.title ?? undefined, agentMode: row.agentMode ?? undefined, mascot: row.mascot ?? undefined, creatorSessionId: row.creatorSessionId ?? undefined,
    triggers: row.triggers.map(trigger => ({ ...trigger, cron: trigger.cron ?? undefined, id: trigger.id ?? "", event: trigger.event ?? "", scheduleKind: trigger.scheduleKind as AutomationScheduleKind ?? "weekdays", minute: trigger.minute ?? 0, time: trigger.time ?? "09:00", dayOfWeek: trigger.dayOfWeek ?? 1, repos: trigger.repos ?? [], repo: trigger.repo ?? "", branch: trigger.branch ?? "", actor: trigger.actor ?? "anyone", labels: trigger.labels ?? [], ignoreBots: trigger.ignoreBots ?? false, ignoreDrafts: trigger.ignoreDrafts ?? false })),
  };
}
export function viewRun(row: WireRun): AutomationRun {
  return { ...row, startedAt: row.startedAt ?? undefined, completedAt: row.completedAt ?? undefined, sessionId: row.sessionId ?? undefined,
    error: row.error ?? undefined, eventKey: row.eventKey ?? undefined, eventKind: row.eventKind ?? undefined, event: row.event ?? undefined, prompt: row.prompt ?? undefined };
}

/**
 * Follows a machine's automations (`env`; undefined is this computer's daemon) through `subscribe`
 * (the app's, part 2 F-D2; the host's by default): the current list, then the whole list after each change.
 * A list that cannot be read is reported to `onError` (with the end reason when the topic ended)
 * and the previous list stays; the next readable list clears it. An automation that cannot be
 * read is left out and reported to `onError` after the rest of the list. Returns the function
 * that stops watching.
 */
export function watchAutomations(
  onValue: (rows: Automation[]) => void,
  onError: (message: string, reason?: EndReason) => void = () => {},
  env?: string,
  subscribe: MachineSubscribe = (topic, params, handlers, machine) => host.subscribe(topic, params, handlers, { env: machine }),
): () => void {
  const receive = (rows: WireAutomation[]) => {
    const next: Automation[] = [];
    const unreadable: string[] = [];
    for (const row of rows) {
      try {
        next.push(viewAutomation(row));
      } catch (error) {
        unreadable.push(`${row.id}: ${error instanceof Error ? error.message : String(error)}`);
      }
    }
    onValue(next);
    if (unreadable.length > 0) onError(`Some automations cannot be read (${unreadable.join("; ")})`);
  };
  const subscription = subscribe("automations", {}, {
    snapshot: receive,
    event: receive,
    end: (reason) => { if (reason !== "unsubscribed") onError(`Automations unavailable: ${reason}`, reason); },
  }, env);
  return () => subscription.close();
}

/** Where an automation's runs go: a new session, or a session of its machine that may be gone. */
export type AutomationDestination =
  | { kind: "new" }
  | { kind: "loading" }
  | { kind: "session"; title: string }
  | { kind: "deleted" }
  | { kind: "unavailable" };

/** The "Runs in" row's words. A session the machine can't tell us about right now isn't called deleted. */
export function automationDestinationLabel(destination: AutomationDestination): string {
  switch (destination.kind) {
    case "new": return "New session";
    case "session": return destination.title;
    case "deleted": return "Deleted session";
    case "loading":
    case "unavailable": return "A session";
  }
}

/**
 * Reads the title of the session `targetSessionId` names once, on machine `env`; the session's own
 * topic also answers for an archived one, which the project lists leave out. Returns the close.
 */
export function readAutomationDestination(
  targetSessionId: string | undefined,
  onValue: (destination: AutomationDestination) => void,
  env?: string,
  subscribe: MachineSubscribe = (topic, params, handlers, machine) => host.subscribe(topic, params, handlers, { env: machine }),
): () => void {
  if (!targetSessionId) { onValue({ kind: "new" }); return () => {}; }
  onValue({ kind: "loading" });
  let read = false;
  let subscription: { close(): void } | undefined;
  subscription = subscribe("session", { sessionId: targetSessionId, view: "chat", window: { turns: 1 } }, {
    snapshot: (sync) => {
      if (read || sync.kind !== "snapshot") return;
      read = true;
      subscription?.close();
      onValue({ kind: "session", title: sync.value.session.title });
    },
    event: () => undefined,
    end: (reason) => {
      if (read || reason === "unsubscribed") return;
      read = true;
      onValue({ kind: reason === "not_found" ? "deleted" : "unavailable" });
    },
  }, env);
  if (read) subscription.close();
  return () => subscription?.close();
}

/** The newest runs of one automation on machine `env`, without their prompts. */
export async function listAutomationRuns(id: string, opts: { signal?: AbortSignal; env?: string } = {}): Promise<AutomationRun[]> {
  return (await host.call("automations.runs.list", { id }, { signal: opts.signal, env: opts.env })).map(viewRun);
}

export async function automationsPausedWith(sessionId: string, opts: { signal?: AbortSignal; env?: string } = {}): Promise<string[]> {
  const links = await host.call("automations.links", { sessionId }, { signal: opts.signal, env: opts.env });
  const names = new Map<string, string>();
  for (const link of links) if (link.relation === "delivers" && !names.has(link.automationId)) names.set(link.automationId, link.name);
  return [...names.values()];
}

export function automationCheckoutLabel(automation: Pick<Automation, "workspaceMode" | "worktreeCwd">): string {
  if (automation.workspaceMode === "current") return "Current checkout";
  if (automation.workspaceMode === "worktree") return "New worktree";
  return automation.worktreeCwd ? projectName(automation.worktreeCwd) : "Existing worktree";
}

export function withAgentRequest(draft: string, request: string): string {
  if (draft.includes(request)) return draft;
  return draft.trim() ? `${draft.trimEnd()}\n\n${request}` : request;
}
