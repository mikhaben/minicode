import type { HostProject, HostSession, HostSessionSummary } from "@minicode/protocol";
import { isSending } from "./pendingSend";
import type { SessionRow } from "./sessionRow";

/** Pinned rows first, then the most recently updated. */
export function compareSessionSummaries(
  a: { id: string; pinned?: boolean; updatedAt: number },
  b: { id: string; pinned?: boolean; updatedAt: number },
): number {
  const pin = Number(!!b.pinned) - Number(!!a.pinned);
  if (pin !== 0) return pin;
  return b.updatedAt - a.updatedAt || a.id.localeCompare(b.id);
}

export function filterSessionsByArchive<T extends { archived?: boolean }>(
  rows: T[],
  showArchived: boolean,
): T[] {
  return rows.filter((row) => !!row.archived === showArchived);
}

export type SessionStatusFields = Pick<HostSessionSummary, "status" | "needsInput" | "latestTurn" | "updatedAt" | "seenAt" | "backgroundTasks" | "sending"> & Partial<Pick<HostSessionSummary, "backgroundAgents" | "openAsk">>;

const FINISHED = new Set(["settled", "failed", "stopped"]);

export function waitsForUser(s: Pick<SessionStatusFields, "needsInput" | "openAsk">): boolean {
  return !!s.needsInput || s.openAsk != null;
}

/** Finished and not opened since: its last turn ended after the session was last seen, and nothing it started still runs. */
export function isUnseen(s: SessionStatusFields): boolean {
  return !isSessionBusy(s) && !waitsForUser(s) && !!s.latestTurn &&
    FINISHED.has(s.latestTurn.state) && s.updatedAt > (s.seenAt ?? 0);
}

export const DONE_HELD_MS = 2150;

export type SessionRowStatus = "needs" | "failed" | "unseen" | "working" | "sending" | "background" | "idle";

type RunFields = Partial<Pick<SessionStatusFields, "status" | "backgroundTasks" | "backgroundAgents" | "sending">>;

/** A turn runs, or the agent yielded while its own subagents still run (backend D278). */
export function isSessionWorking(s: RunFields): boolean {
  return s.status === "running" || (s.backgroundAgents ?? 0) > 0;
}

/**
 * Busy: working, sending (`isSending`: a message of the user's waits out its Undo window on the
 * machine, backend D276, or this device sent one it hasn't seen held yet, `sentHere`), or
 * background (its turn ended while background commands it started still run, backend D278).
 * None of them has finished, so lists place each with the working rows and none reads unseen.
 */
export function isSessionBusy(s: RunFields, sentHere = false): boolean {
  return isSessionWorking(s) || isSending(s, sentHere) || (s.backgroundTasks ?? 0) > 0;
}

/**
 * The row's dot, highest priority first: needs input, failed (only while nothing is busy),
 * working, sending, background, finished unseen, idle (parent ruling 2026-10-23, iOS plan D112).
 */
export function sessionRowStatus(s: SessionStatusFields): SessionRowStatus {
  if (waitsForUser(s)) return "needs";
  if (s.latestTurn?.state === "failed" && !isSessionBusy(s)) return "failed";
  if (isSessionWorking(s)) return "working";
  if (isSending(s)) return "sending";
  if (isSessionBusy(s)) return "background";
  if (isUnseen(s)) return "unseen";
  return "idle";
}

/** What a conversation's header says its session is doing. */
export type HeaderStatus = "approval" | "question" | "failed" | "working" | "background" | "idle";

/**
 * A conversation header's run status from its list row and, while it is open, its live value,
 * which wins for whether a turn runs and what still runs in the background. Its rule is the list
 * row's (`sessionRowStatus`): the agent's own subagents running count as working (backend D278)
 * and a message in its Undo window as working too; background commands alone, with no turn or
 * subagent running, read as background; the row's attention tells an approval from a question,
 * and an attention kind this build doesn't know asks for the user's OK.
 */
export function sessionHeaderStatus(row: HostSessionSummary | undefined, live?: HostSession): HeaderStatus {
  const fields: SessionStatusFields = {
    status: live ? (live.session.busy ? "running" : live.status) : row?.status ?? "idle",
    needsInput: row?.needsInput,
    latestTurn: row?.latestTurn,
    updatedAt: live?.updatedAt ?? row?.updatedAt ?? 0,
    seenAt: live ? live.seenAt : row?.seenAt,
    backgroundTasks: live ? live.session.backgroundTasks?.length : row?.backgroundTasks,
    backgroundAgents: live ? live.session.backgroundAgents : row?.backgroundAgents,
    sending: live ? isSending(live.session) : row?.sending,
  };
  switch (sessionRowStatus(fields)) {
    case "needs": return row?.attention?.kind === "question" ? "question" : "approval";
    case "failed": return "failed";
    case "working": case "sending": return "working";
    case "background": return "background";
    case "unseen": case "idle": return "idle";
  }
}

/** What a session list row shows in its time's place, on the desktop and the iPhone alike. */
export type SessionRowIndicator =
  | { kind: Exclude<SessionRowStatus, "idle"> | "draft"; label: string }
  | { kind: "time" };

/**
 * A list row's indicator, which replaces its time: needs input, then working, sending, background, failed,
 * finished and not opened, a draft, else the time. `status` is the row's over its agents;
 * `agentsRunning` counts its agents that run a turn, Minicode's and the harness's own subagents,
 * which a working row names.
 */
export function sessionRowIndicator(
  status: SessionRowStatus,
  agentsRunning: number,
  session: { draft?: boolean },
): SessionRowIndicator {
  if (status === "needs") return { kind: "needs", label: "Need approval" };
  if (status === "working" || agentsRunning > 0) return { kind: "working", label: agentsRunning ? `${agentsRunning} working...` : "Working..." };
  if (status === "sending") return { kind: "sending", label: "Sending…" };
  if (status === "background") return { kind: "background", label: "Background..." };
  if (status === "failed") return { kind: "failed", label: "Failed" };
  if (status === "unseen") return { kind: "unseen", label: "Done" };
  if (session.draft) return { kind: "draft", label: "Draft" };
  return { kind: "time" };
}

export const SESSION_PRIORITY = { needs: 0, working: 1, idle: 2 } as const;

/** Needs input and failures share one placement group; their indicators remain distinct. */
export const SESSION_STATUS_PRIORITY: Record<SessionRowStatus, number> = {
  needs: SESSION_PRIORITY.needs, failed: SESSION_PRIORITY.needs,
  unseen: SESSION_PRIORITY.idle, working: SESSION_PRIORITY.working, sending: SESSION_PRIORITY.working,
  background: SESSION_PRIORITY.working, idle: SESSION_PRIORITY.idle,
};

/**
 * A session's agents list's placement groups: attention, then work, then finished, then idle.
 * Working leads finished here because nobody opens an agent to mark its finish seen, so finished
 * agents would otherwise pile up above the ones still at work (owner, 2026-10-22).
 */
export const AGENT_PRIORITY = { needs: SESSION_PRIORITY.needs, working: 1, done: 2, idle: 3 } as const;

export type ActivityFields = Pick<HostSessionSummary, "createdAt" | "latestTurn">;

export function sessionActivityAt({ createdAt, latestTurn }: ActivityFields): number {
  return Math.max(createdAt, latestTurn?.startedAt ?? 0, latestTurn?.endedAt ?? 0, latestTurn?.lastUserInputAt ?? 0);
}

type ActiveSession = { id: string; pinned?: boolean; activityAt: number; userInputAt?: number | null };

export function orderSessionsByActivity<T extends ActiveSession>(
  sessions: readonly T[],
  priorityOf: (session: T) => number,
  keyOf: (session: T) => string = session => session.id,
): T[] {
  return [...sessions].sort((a, b) =>
    Number(!!b.pinned) - Number(!!a.pinned) ||
    priorityOf(a) - priorityOf(b) ||
    b.activityAt - a.activityAt ||
    keyOf(a).localeCompare(keyOf(b)));
}

export type WorkingKeys = ReadonlyMap<string, number>;

export function holdWorkingPlaces<T extends ActiveSession>(
  sessions: readonly T[],
  priorityOf: (session: T) => number,
  previous: WorkingKeys,
): { sessions: T[]; keys: Map<string, number> } {
  const keys = new Map<string, number>();
  for (const session of sessions) {
    if (priorityOf(session) === SESSION_PRIORITY.working) {
      keys.set(session.id, Math.max(previous.get(session.id) ?? session.activityAt, session.userInputAt ?? -Infinity));
    }
  }
  return {
    sessions: sessions.map(session => {
      const key = keys.get(session.id);
      return key === undefined ? session : { ...session, activityAt: key };
    }),
    keys,
  };
}

/**
 * A row back in a group it left this recently takes its old place there instead of arriving first.
 * Policy: a session whose background work ends reads as finished until its agent picks the work
 * back up, and that return must not jump the rows it was working beside; a later return is a new
 * arrival.
 */
export const GROUP_RETURN_MS = 30_000;

type SessionPlace = { priority: number; index: number; left?: { priority: number; index: number; at: number } };

/** App-lifetime placement, keyed by machine and session, independent of filters and view mode. */
export type SessionPlaces = ReadonlyMap<string, SessionPlace>;

type OrderedSession = { id: string; pinned?: boolean; updatedAt: number };

function placeIn(place: SessionPlace | undefined, priority: number, now: number): number | undefined {
  if (place?.priority === priority) return place.index;
  const left = place?.left;
  return left?.priority === priority && now - left.at <= GROUP_RETURN_MS ? left.index : undefined;
}

export function orderSessionsByPriority<T extends OrderedSession>(
  sessions: readonly T[],
  priorityOf: (session: T) => number,
  previous: SessionPlaces,
  keyOf: (session: T) => string = session => session.id,
  now = Date.now(),
): T[] {
  const rows = sessions.map(session => {
    const key = keyOf(session), priority = priorityOf(session);
    return { session, key, priority, index: placeIn(previous.get(key), priority, now) };
  });
  return rows.sort((a, b) => {
    const pin = Number(!!b.session.pinned) - Number(!!a.session.pinned);
    if (pin !== 0) return pin;
    const group = a.priority - b.priority;
    if (group !== 0) return group;
    if (a.index !== undefined && b.index !== undefined) return a.index - b.index;
    if (a.index !== undefined) return 1;
    if (b.index !== undefined) return -1;
    return b.session.updatedAt - a.session.updatedAt || a.key.localeCompare(b.key);
  }).map(row => row.session);
}

/**
 * Retain hidden members' positions too; only a new row or a status-group entry claims a new index,
 * except a return within `GROUP_RETURN_MS`, which takes back the index it left.
 */
export function sessionPlaces<T extends { id: string }>(
  ordered: readonly T[],
  priorityOf: (session: T) => number,
  previous: SessionPlaces = new Map(),
  keyOf: (session: T) => string = session => session.id,
  now = Date.now(),
): SessionPlaces {
  const places = new Map(previous);
  let next = 0;
  for (const place of previous.values()) next = Math.min(next, place.index);
  next -= ordered.length;
  for (const session of ordered) {
    const key = keyOf(session), priority = priorityOf(session);
    const place = places.get(key);
    if (place?.priority === priority) continue;
    const index = placeIn(place, priority, now) ?? next++;
    places.set(key, { priority, index, ...(place && { left: { priority: place.priority, index: place.index, at: now } }) });
  }
  return places;
}

/** A home row: a session on its machine. Equal session ids on two machines are two rows (root E36). */
export type SessionListRow = {
  machine: string;
  session: SessionStatusFields & ActivityFields & Pick<SessionRow, "id" | "projectId" | "pinned">;
};

/**
 * A home list section. A project group has its machine and project id, and its project when the
 * project is in the list given; a priority group has its status, the "Needs you" group also
 * holds failed rows and the "Working" group sending and background ones; the Pinned group holds every pinned row. The `headerless` group holds the rows
 * of projects the user never added, which no header names.
 */
export type SessionGroup<T extends SessionListRow = SessionListRow> = {
  key: string;
  title: string;
  machine?: string;
  projectId?: string;
  project?: HostProject;
  status?: Exclude<SessionRowStatus, "failed" | "sending" | "background" | "unseen">;
  pinned?: true;
  headerless?: true;
  rows: T[];
};

const PRIORITY_GROUPS: { status: Exclude<SessionRowStatus, "failed" | "sending" | "background" | "unseen">; title: string }[] = [
  { status: "needs", title: "Needs you" },
  { status: "working", title: "Working" },
  { status: "idle", title: "Idle" },
];

/** A project's name as the apps show it: the label its owner gave it, else its folder's name. */
export function projectTitle(project: Pick<HostProject, "name" | "label">): string {
  return project.label?.trim() || project.name;
}

/**
 * Whether the user added the project, so the apps offer it as a project choice: a folder the machine
 * registered only for an agent's work is `unlisted`, and its sessions stay reachable without one.
 */
export function isListedProject(project: Pick<HostProject, "unlisted">): boolean {
  return !project.unlisted;
}

/**
 * The rows a session list shows: of `rows`, the ones with no ancestor among them, which count their
 * agents in their own row. An attached agent shows under its parent whatever project it runs in, and
 * gets a row only when no ancestor of it is listed. `sessions` is the tree to climb, for ancestors
 * the list itself leaves out.
 */
export function flatListRoots<T extends { id: string; parentSessionId?: string | null }>(
  rows: readonly T[],
  sessions: readonly { id: string; parentSessionId?: string | null }[] = rows,
): T[] {
  if (!rows.some(row => row.parentSessionId)) return [...rows];
  const byId = new Map(sessions.map(row => [row.id, row]));
  const shown = new Set(rows.map(row => row.id));
  return rows.filter(row => {
    if (!row.parentSessionId) return true;
    const seen = new Set([row.id]);
    for (let parent: string | null | undefined = row.parentSessionId; parent && !seen.has(parent); parent = byId.get(parent)?.parentSessionId) {
      if (shown.has(parent)) return false;
      seen.add(parent);
    }
    return true;
  });
}

/** A project group's key: the machine and the project id, so equal project ids on two machines stay apart. */
export function projectGroupKey(machine: string, projectId: string): string {
  return `${machine}\n${projectId}`;
}

export function groupSessions<T extends SessionListRow>(
  rows: T[],
  view: "projects" | "priority",
  projects: readonly { machine: string; project: HostProject }[],
  { pinned = true, status: statusOf = (row) => sessionRowStatus(row.session), compare }: { pinned?: boolean; status?: (row: T) => SessionRowStatus; compare?: (a: T, b: T) => number } = {},
): SessionGroup<T>[] {
  const status = new Map(rows.map((row) => [row, statusOf(row)]));
  const order = compare ?? ((a: T, b: T) =>
    SESSION_STATUS_PRIORITY[status.get(a)!] - SESSION_STATUS_PRIORITY[status.get(b)!] ||
    Number(status.get(b) === "needs") - Number(status.get(a) === "needs") ||
    sessionActivityAt(b.session) - sessionActivityAt(a.session) ||
    a.session.id.localeCompare(b.session.id) ||
    a.machine.localeCompare(b.machine));
  const groups: SessionGroup<T>[] = [];
  const pins = pinned ? rows.filter((row) => row.session.pinned) : [];
  if (pins.length > 0) groups.push({ key: "pinned", title: "Pinned", pinned: true, rows: pins.sort(order) });
  const rest = pins.length > 0 ? rows.filter((row) => !row.session.pinned) : rows;
  if (view === "priority") {
    for (const { status: group, title } of PRIORITY_GROUPS) {
      const list = rest.filter((row) => {
        const rowStatus = status.get(row)!;
        return rowStatus === group || (group === "needs" && rowStatus === "failed") ||
          (group === "working" && (rowStatus === "sending" || rowStatus === "background")) ||
          (group === "idle" && rowStatus === "unseen");
      });
      if (list.length > 0) groups.push({ key: group, title, status: group, rows: list.sort(order) });
    }
    return groups;
  }
  const byProject = new Map<string, T[]>();
  for (const row of rest) {
    const key = projectGroupKey(row.machine, row.session.projectId);
    const list = byProject.get(key);
    if (list) list.push(row);
    else byProject.set(key, [row]);
  }
  const unlisted: T[] = [];
  for (const { machine, project } of projects) {
    const key = projectGroupKey(machine, project.id);
    const list = byProject.get(key);
    if (!list) continue;
    byProject.delete(key);
    if (isListedProject(project)) groups.push({ key, title: projectTitle(project), machine, projectId: project.id, project, rows: list.sort(order) });
    else unlisted.push(...list);
  }
  for (const [key, list] of byProject) {
    const { machine, session } = list[0];
    groups.push({ key, title: session.projectId, machine, projectId: session.projectId, rows: list.sort(order) });
  }
  if (unlisted.length > 0) groups.push({ key: "unlisted", title: "", headerless: true, rows: unlisted.sort(order) });
  return groups;
}
