import type {
  Job,
  JobStopBy,
  JobsActiveState,
  RemoteAgentLink,
  RemoteChildState,
} from "@minicode/protocol";

const JOB_LOG_MAX_BYTES = 4 * 1024 * 1024;

export type JobDisplayState =
  | { kind: "waiting"; position?: number }
  | { kind: "sending_source" }
  | { kind: "running" }
  | { kind: "stop_pending" }
  | { kind: "machine_offline"; lastState: string }
  | { kind: "passed" }
  | { kind: "failed"; code: number }
  | { kind: "signaled"; signal: number }
  | { kind: "stopped"; by: string }
  | { kind: "not_started"; message: string }
  | { kind: "lost"; message: string };

function stopByLabel(by: JobStopBy): string {
  switch (by) {
    case "user":
      return "by user";
    case "agent":
      return "by agent";
    case "timeout":
      return "timeout";
    case "battery":
      return "battery";
    case "maxWait":
      return "max wait";
    case "ownerGone":
      return "caller exited";
    default:
      return "stopped";
  }
}

function activeLabel(job: Job): string {
  if (job.stopRequested) return "stopping";
  if (job.status === "preparing") return "sending source";
  if (job.status === "queued") {
    return job.queuePosition != null ? `waiting #${job.queuePosition}` : "waiting";
  }
  if (job.status === "starting" || job.status === "running") return "running";
  return "unknown";
}

export function classifyJob(job: Job, machineOffline: boolean): JobDisplayState {
  if (job.status !== "ended") {
    if (machineOffline && job.role === "origin") {
      return { kind: "machine_offline", lastState: activeLabel(job) };
    }
    if (job.stopRequested) {
      return { kind: "stop_pending" };
    }
    if (job.status === "preparing") return { kind: "sending_source" };
    if (job.status === "queued") {
      return job.queuePosition != null
        ? { kind: "waiting", position: job.queuePosition }
        : { kind: "waiting" };
    }
    return { kind: "running" };
  }
  const outcome = job.outcome;
  if (!outcome) return { kind: "lost", message: "ended without an outcome" };
  switch (outcome.kind) {
    case "exited":
      return outcome.code === 0 ? { kind: "passed" } : { kind: "failed", code: outcome.code };
    case "signaled":
      return { kind: "signaled", signal: outcome.signal };
    case "stopped":
      return { kind: "stopped", by: stopByLabel(outcome.by) };
    case "notStarted":
      return { kind: "not_started", message: outcome.message };
    case "lost":
      return { kind: "lost", message: outcome.message };
    default:
      return { kind: "lost", message: "ended without an outcome" };
  }
}

export function isJobMachineOffline(job: Job, active: JobsActiveState | undefined): boolean {
  if (job.role !== "origin" || !job.machineId) return false;
  const remote = active?.remoteMachines?.find((m) => m.environmentId === job.machineId);
  return remote ? !remote.online : false;
}

export type SessionJob = { machine: string; job: Job; agent?: string; offline: boolean };

export type SessionJobSource = {
  machine: string;
  active: JobsActiveState | undefined;
  names: ReadonlyMap<string, string>;
  sessionId?: string;
};

export function sessionJobs(sources: readonly SessionJobSource[]): SessionJob[] {
  const running: SessionJob[] = [];
  const queued: SessionJob[] = [];
  const recent: SessionJob[] = [];
  for (const { machine, active, names, sessionId } of sources) {
    const collect = (jobs: readonly Job[] | undefined, into: SessionJob[]) => {
      for (const job of jobs ?? []) {
        if (!job.sessionId || job.role === "runner") continue;
        const agent = names.get(job.sessionId);
        if (agent === undefined && job.sessionId !== sessionId) continue;
        into.push({ machine, job, agent, offline: isJobMachineOffline(job, active) });
      }
    };
    collect(active?.running, running);
    collect(active?.queued, queued);
    collect(active?.recent, recent);
  }
  return inJobOrder(running, queued, recent);
}

function inJobOrder(running: SessionJob[], queued: SessionJob[], recent: SessionJob[]): SessionJob[] {
  const position = ({ job }: SessionJob) => job.queuePosition ?? Number.MAX_SAFE_INTEGER;
  const ended = ({ job }: SessionJob) => job.endedAt ?? job.updatedAt;
  return [
    ...running,
    ...queued.sort((a, b) => position(a) - position(b)),
    ...recent.sort((a, b) => ended(b) - ended(a)),
  ];
}

export function machineJobs(machine: string, active: JobsActiveState | undefined): SessionJob[] {
  const rows = (jobs: readonly Job[] = []): SessionJob[] =>
    jobs.map((job) => ({ machine, job, offline: isJobMachineOffline(job, active) }));
  return inJobOrder(rows(active?.running), rows(active?.queued), rows(active?.recent));
}

export function jobStateLabel(state: JobDisplayState): string {
  switch (state.kind) {
    case "waiting":
      return state.position != null ? `Waiting #${state.position}` : "Waiting";
    case "sending_source":
      return "Sending source";
    case "running":
      return "Running";
    case "stop_pending":
      return "Stopping";
    case "machine_offline":
      return `Machine offline (${state.lastState})`;
    case "passed":
      return "Passed";
    case "failed":
      return `Failed (exit ${state.code})`;
    case "signaled":
      return `Failed (signal ${state.signal})`;
    case "stopped":
      return `Stopped (${state.by})`;
    case "not_started":
      return "Not started";
    case "lost":
      return "Lost";
  }
}

export function canStopJob(job: Job): boolean {
  return job.status !== "ended";
}

export function emptyJobLogText(job: Job): string {
  return job.role === "local" && job.status === "ended"
    ? "No output captured."
    : "No output yet.";
}

export function remoteChildStateLabel(state: RemoteChildState): string {
  switch (state) {
    case "preparing":
      return "Starting";
    case "running":
      return "Running";
    case "waiting_for_user":
      return "Waiting for you";
    case "idle":
      return "Idle";
    case "offline":
      return "Offline";
    case "stopped":
      return "Stopped";
    case "failed":
      return "Failed";
    case "archiving":
      return "Archiving";
    case "archived":
      return "Archived";
    default:
      return "Unknown";
  }
}

export function isDiscardingCheckout(child: RemoteAgentLink): boolean {
  return Boolean(child.keptOnRemote) && child.state === "archiving";
}

export function canDiscardCheckout(child: RemoteAgentLink): boolean {
  return Boolean(child.keptOnRemote) && child.state !== "archiving";
}

export function machineSlotsSummary(active: JobsActiveState): string {
  const running =
    active.running.filter((job) => job.role !== "origin").length + active.otherAppsRunning;
  const queued =
    active.queued.filter((job) => job.role !== "origin").length + active.otherAppsQueued;
  const parts = [`${running}/${active.slots} slots`];
  if (queued > 0) parts.push(`${queued} queued`);
  if (active.paused) parts.push("paused");
  if (active.batteryBlocked) parts.push("battery hold");
  if (active.updateReserved) parts.push("update pending");
  return parts.join(" · ");
}

export function capLogText(text: string, maxChars: number = JOB_LOG_MAX_BYTES): {
  text: string;
  truncated: boolean;
} {
  if (text.length <= maxChars) return { text, truncated: false };
  return { text: text.slice(text.length - maxChars), truncated: true };
}
