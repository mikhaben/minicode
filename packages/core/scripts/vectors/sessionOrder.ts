import type { HostSessionSummary, LatestTurn } from "@minicode/protocol";
import { holdWorkingPlaces, orderSessionsByActivity, orderSessionsByPriority, sessionActivityAt, sessionPlaces, sessionRowStatus, SESSION_STATUS_PRIORITY, type SessionPlaces } from "../../src/sessionList";
import { holdWork, isWorkOver, workHoldDeadline, type WorkHolds } from "../../src/workHold";

type OrderStep = { now: number; entries: { id: string; pinned?: boolean; updatedAt: number; priority: number }[] };

const ORDER_INPUTS: { steps: OrderStep[] }[] = [
  {
    steps: [
      { now: 10, entries: [{ id: "other", updatedAt: 2, priority: 2 }, { id: "sent", updatedAt: 1, priority: 2 }] },
      { now: 11, entries: [{ id: "other", updatedAt: 2, priority: 2 }, { id: "sent", updatedAt: 5, priority: 2 }] },
      { now: 12, entries: [{ id: "other", updatedAt: 9, priority: 2 }, { id: "sent", updatedAt: 5, priority: 2 }] },
    ],
  },
  {
    steps: [
      { now: 0, entries: [{ id: "a", updatedAt: 3, priority: 2 }, { id: "b", updatedAt: 2, priority: 2 }, { id: "c", updatedAt: 1, priority: 2 }] },
      { now: 1000, entries: [{ id: "a", updatedAt: 3, priority: 1 }, { id: "b", updatedAt: 2, priority: 2 }, { id: "c", updatedAt: 1, priority: 2 }] },
      { now: 21000, entries: [{ id: "a", updatedAt: 4, priority: 2 }, { id: "b", updatedAt: 2, priority: 2 }, { id: "c", updatedAt: 1, priority: 2 }] },
      { now: 22000, entries: [{ id: "a", updatedAt: 4, priority: 1 }, { id: "b", updatedAt: 2, priority: 2 }, { id: "c", updatedAt: 1, priority: 2 }] },
      { now: 60000, entries: [{ id: "a", updatedAt: 5, priority: 2 }, { id: "b", updatedAt: 2, priority: 2 }, { id: "c", updatedAt: 1, priority: 2 }] },
    ],
  },
  {
    steps: [
      { now: 0, entries: [{ id: "old", updatedAt: 1, priority: 0 }, { id: "idle-new", updatedAt: 9, priority: 3 }, { id: "idle-old", updatedAt: 2, priority: 3 }] },
      {
        now: 5,
        entries: [
          { id: "old", updatedAt: 1, priority: 0 },
          { id: "new", updatedAt: 0, priority: 0 },
          { id: "idle-new", updatedAt: 9, priority: 3 },
          { id: "idle-old", updatedAt: 20, priority: 3 },
          { id: "pin", pinned: true, updatedAt: 0, priority: 3 },
        ],
      },
    ],
  },
  {
    steps: [
      {
        now: 0,
        entries: ["b", "a1", "a-1", "a-10", "a", "B", "A", "a0", "ab", "aB", "Ab", "session-rich", "session2", "session-10"]
          .map((id) => ({ id, updatedAt: 1, priority: 3 })),
      },
      {
        now: 0,
        entries: ["b", "a1", "a-1", "a-10", "a", "B", "A", "a0"].map((id) => ({ id, updatedAt: 1, priority: 2 })),
      },
    ],
  },
];

function runOrder(steps: OrderStep[]) {
  let places: SessionPlaces = new Map();
  return steps.map(({ now, entries }) => {
    const priority = (entry: OrderStep["entries"][number]) => entry.priority;
    const ordered = orderSessionsByPriority(entries, priority, places, undefined, now);
    places = sessionPlaces(ordered, priority, places, undefined, now);
    return {
      ordered: ordered.map((entry) => entry.id),
      places: Object.fromEntries([...places].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))),
    };
  });
}

function session(id: string, patch: Partial<HostSessionSummary>, turn?: Omit<LatestTurn, "runId">): HostSessionSummary {
  return {
    id, projectId: "p1", cwd: "/tmp/project-a", harness: "codex", model: "gpt-5", runtimeMode: "supervised",
    title: id, status: "idle", revision: 1, createdAt: 1, updatedAt: 1,
    ...(turn ? { latestTurn: { runId: `run-${id}`, ...turn } } : {}),
    ...patch,
  };
}

const ACTIVITY_INPUTS: { sessions: HostSessionSummary[]; pinned: string[] }[] = [
  {
    sessions: [
      session("created-late", { createdAt: 70 }),
      session("read", { updatedAt: 60, seenAt: 61 }, { state: "settled", startedAt: 20, endedAt: 60 }),
      session("unread", { updatedAt: 50 }, { state: "settled", startedAt: 10, endedAt: 50 }),
      session("streaming", { status: "running", updatedAt: 999 }, { state: "running", startedAt: 5 }),
      session("steered", { status: "running", updatedAt: 40 }, { state: "running", startedAt: 3, lastUserInputAt: 40 }),
      session("asks", { needsInput: true, updatedAt: 2 }, { state: "running", startedAt: 2 }),
    ],
    pinned: [],
  },
  {
    sessions: [
      session("b", { updatedAt: 9 }, { state: "settled", startedAt: 1, endedAt: 9 }),
      session("a", { updatedAt: 9 }, { state: "settled", startedAt: 1, endedAt: 9 }),
      session("pin", { createdAt: 0 }),
    ],
    pinned: ["pin"],
  },
];

function runActivity({ sessions, pinned }: (typeof ACTIVITY_INPUTS)[number]) {
  const entries = sessions.map((row) => ({ id: row.id, pinned: pinned.includes(row.id), activityAt: sessionActivityAt(row), row }));
  return {
    activity: Object.fromEntries(entries.map((entry) => [entry.id, entry.activityAt])),
    ordered: orderSessionsByActivity(entries, (entry) => SESSION_STATUS_PRIORITY[sessionRowStatus(entry.row)]).map((entry) => entry.id),
  };
}

const WORKING_INPUTS: { steps: HostSessionSummary[][] }[] = [
  {
    steps: [
      [
        session("top", { status: "running" }, { state: "running", startedAt: 30 }),
        session("lower", { status: "running" }, { state: "running", startedAt: 20 }),
        session("idle", {}, { state: "settled", startedAt: 1, endedAt: 2 }),
      ],
      [
        session("top", { status: "running" }, { state: "running", startedAt: 30 }),
        session("lower", { backgroundTasks: 1 }, { state: "settled", startedAt: 20, endedAt: 40 }),
        session("idle", {}, { state: "settled", startedAt: 1, endedAt: 2 }),
      ],
      [
        session("top", { status: "running" }, { state: "running", startedAt: 30 }),
        session("lower", { status: "running" }, { state: "running", startedAt: 50 }),
        session("idle", { status: "running" }, { state: "running", startedAt: 55 }),
      ],
      [
        session("top", { status: "running" }, { state: "running", startedAt: 30 }),
        session("lower", {}, { state: "settled", startedAt: 50, endedAt: 70 }),
        session("idle", { status: "running" }, { state: "running", startedAt: 55 }),
      ],
    ],
  },
  {
    steps: [
      [
        session("b", { status: "running" }, { state: "running", startedAt: 5 }),
        session("a", { status: "running" }, { state: "running", startedAt: 5 }),
        session("asks", { needsInput: true }, { state: "running", startedAt: 9 }),
      ],
      [
        session("b", { status: "running" }, { state: "running", startedAt: 5 }),
        session("a", { status: "running" }, { state: "running", startedAt: 5 }),
        session("asks", { status: "running" }, { state: "running", startedAt: 9 }),
      ],
    ],
  },
  {
    steps: [
      [
        session("peer", { status: "running" }, { state: "running", startedAt: 30, lastUserInputAt: 30 }),
        session("older", { sending: true }, { state: "settled", startedAt: 10, endedAt: 20, lastUserInputAt: 10 }),
      ],
      [
        session("peer", { status: "running" }, { state: "running", startedAt: 30, lastUserInputAt: 30 }),
        session("older", { status: "running" }, { state: "running", startedAt: 35, lastUserInputAt: 40 }),
      ],
      [
        session("peer", { status: "running", updatedAt: 60 }, { state: "running", startedAt: 50 }),
        session("older", { status: "running" }, { state: "running", startedAt: 35, lastUserInputAt: 40 }),
      ],
    ],
  },
];

function runWorking({ steps }: (typeof WORKING_INPUTS)[number]) {
  let keys: ReadonlyMap<string, number> = new Map();
  return steps.map((sessions) => {
    const priority = (entry: { row: HostSessionSummary }) => SESSION_STATUS_PRIORITY[sessionRowStatus(entry.row)];
    const held = holdWorkingPlaces(sessions.map((row) => ({
      id: row.id, activityAt: sessionActivityAt(row), userInputAt: row.latestTurn?.lastUserInputAt, row,
    })), priority, keys);
    keys = held.keys;
    return {
      ordered: orderSessionsByActivity(held.sessions, priority).map((entry) => entry.id),
      keys: Object.fromEntries([...keys].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))),
    };
  });
}

const settledAt = (id: string, state: LatestTurn["state"], patch: Partial<HostSessionSummary> = {}) =>
  session(id, { updatedAt: 40, ...patch }, { state, startedAt: 20, endedAt: 40 });
const at = (now: number, agents: number, ...sessions: HostSessionSummary[]) => ({ now, agents, sessions });
const LIVE = session("s", { status: "running" }, { state: "running", startedAt: 20 });

const HOLD_INPUTS: { steps: ReturnType<typeof at>[] }[] = [
  { steps: [at(0, 0, LIVE), at(10_000, 0, settledAt("s", "settled")), at(12_607, 0, settledAt("s", "settled")), at(12_608, 0, LIVE), at(20_000, 0, settledAt("s", "settled"))] },
  { steps: [at(0, 0, LIVE), at(10_000, 0, settledAt("s", "failed")), at(12_999, 0, settledAt("s", "failed")), at(13_000, 0, settledAt("s", "failed")), at(13_001, 0, settledAt("s", "failed"))] },
  { steps: [at(0, 2, session("s", { backgroundTasks: 1 }, { state: "settled", startedAt: 1, endedAt: 2 })), at(5, 0, settledAt("s", "settled", { seenAt: 50 })), at(3_005, 0, settledAt("s", "settled", { seenAt: 50 }))] },
  { steps: [at(0, 0, LIVE), at(5, 0, settledAt("s", "settled")), at(6, 0, { ...LIVE, needsInput: true }), at(7, 0, settledAt("s", "settled"))] },
  { steps: [at(0, 0, LIVE), at(5, 0, settledAt("s", "stopped"))] },
  { steps: [at(0, 0, LIVE), at(5, 0, settledAt("s", "settled")), at(6, 0, settledAt("s", "settled", { archived: true }))] },
  { steps: [at(0, 0, LIVE), at(5, 0, settledAt("s", "settled", { scheduledResumeAt: 99_000 }))] },
  { steps: [at(0, 0, LIVE), at(5, 0, session("s", { updatedAt: 40 }, { state: "settled", startedAt: 20, endedAt: 40, quota: { reason: "usageLimit", resetsAt: 99_000 } }))] },
  { steps: [at(0, 0, settledAt("s", "settled")), at(5, 0, settledAt("s", "settled", { sending: true })), at(6, 0, settledAt("s", "settled"))] },
  { steps: [at(0, 0, LIVE, { ...LIVE, id: "t" }), at(5, 0, settledAt("s", "settled"), { ...LIVE, id: "t" }), at(1_000, 0, settledAt("s", "settled"), settledAt("t", "settled")), at(1_500, 0, settledAt("t", "settled")), at(1_600, 0, settledAt("s", "settled"), settledAt("t", "settled"))] },
];

function runHold({ steps }: (typeof HOLD_INPUTS)[number]) {
  let holds: WorkHolds = new Map();
  return steps.map(({ now, agents, sessions }) => {
    const held = holdWork(sessions.map((row) => ({ key: row.id, work: { status: sessionRowStatus(row), agents }, over: isWorkOver(row) })), holds, now);
    holds = held.holds;
    return { shown: held.shown, deadline: workHoldDeadline(holds) ?? null };
  });
}

export const SESSION_ORDER_VECTORS: Record<string, () => string> = {
  "session-list/order": () =>
    `${JSON.stringify(ORDER_INPUTS.map((input) => ({ input, output: runOrder(input.steps) })), null, 2)}\n`,
  "session-list/activity-order": () =>
    `${JSON.stringify(ACTIVITY_INPUTS.map((input) => ({ input, output: runActivity(input) })), null, 2)}\n`,
  "session-list/work-hold": () =>
    `${JSON.stringify(HOLD_INPUTS.map((input) => ({ input, output: runHold(input) })), null, 2)}\n`,
  "session-list/working-order": () =>
    `${JSON.stringify(WORKING_INPUTS.map((input) => ({ input, output: runWorking(input) })), null, 2)}\n`,
};
