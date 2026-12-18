import { describe, expect, it } from "vitest";
import type { HostProject, HostSession, HostSessionSummary, TurnState } from "@minicode/protocol";
import {
  AGENT_PRIORITY,
  compareSessionSummaries,
  filterSessionsByArchive,
  groupSessions,
  isSessionBusy,
  isUnseen,
  holdWorkingPlaces,
  orderSessionsByActivity,
  orderSessionsByPriority,
  sessionActivityAt,
  SESSION_PRIORITY,
  SESSION_STATUS_PRIORITY,
  sessionPlaces,
  type SessionPlaces,
  type WorkingKeys,
  sessionHeaderStatus,
  sessionRowIndicator,
  sessionRowStatus,
} from "./sessionList";

function row(id: string, patch: Partial<HostSessionSummary> = {}, turn?: TurnState): HostSessionSummary {
  return {
    id,
    projectId: "p1",
    cwd: "/tmp/project-a",
    harness: "codex",
    model: "gpt-5",
    runtimeMode: "supervised",
    title: `codex · ${id}`,
    status: "idle",
    revision: 1,
    createdAt: 1,
    updatedAt: 100,
    ...(turn ? { latestTurn: { runId: `run-${id}`, state: turn, startedAt: patch.updatedAt ?? 100 } } : {}),
    ...patch,
  };
}

describe("filterSessionsByArchive", () => {
  it("hides archived sessions by default", () => {
    const rows = [row("a1"), row("a2", { archived: true })];
    expect(filterSessionsByArchive(rows, false).map((r) => r.id)).toEqual(["a1"]);
  });

  it("shows only archived sessions when filtered", () => {
    const rows = [row("a1"), row("a2", { archived: true })];
    expect(filterSessionsByArchive(rows, true).map((r) => r.id)).toEqual(["a2"]);
  });
});

describe("compareSessionSummaries", () => {
  it("puts pinned rows first, then the newest", () => {
    const rows = [row("old", { updatedAt: 1 }), row("new", { updatedAt: 9 }), row("pin", { updatedAt: 0, pinned: true })];
    expect(rows.sort(compareSessionSummaries).map((r) => r.id)).toEqual(["pin", "new", "old"]);
  });
});

describe("isUnseen", () => {
  it("marks a finished turn newer than the last visit", () => {
    for (const state of ["settled", "failed", "stopped"] as const) {
      expect(isUnseen(row("a", { updatedAt: 200, seenAt: 100 }, state))).toBe(true);
    }
    expect(isUnseen(row("a", { updatedAt: 200 }, "settled"))).toBe(true);
  });

  it("treats a visit at or after the last update as seen", () => {
    expect(isUnseen(row("a", { updatedAt: 200, seenAt: 200 }, "settled"))).toBe(false);
    expect(isUnseen(row("a", { updatedAt: 200, seenAt: 300 }, "settled"))).toBe(false);
  });

  it("never marks a running, waiting, unfinished or never-run session", () => {
    expect(isUnseen(row("a", { status: "running" }, "settled"))).toBe(false);
    expect(isUnseen(row("a", { needsInput: true }, "settled"))).toBe(false);
    expect(isUnseen(row("a", {}, "running"))).toBe(false);
    expect(isUnseen(row("a", {}, "interrupted"))).toBe(false);
    expect(isUnseen(row("a"))).toBe(false);
  });

  // Owner report 2026-10-23. Defect: a session whose turn ended over background work still
  // running gets the Done mark (its tab's check) while it works.
  it("never marks a session whose background work still runs", () => {
    expect(isUnseen(row("a", { updatedAt: 200, backgroundTasks: 1 }, "settled"))).toBe(false);
  });
});

describe("sessionRowStatus", () => {
  it("ranks needs input over failed over unseen over working over idle", () => {
    expect(sessionRowStatus(row("a", { needsInput: true, status: "running" }, "failed"))).toBe("needs");
    expect(sessionRowStatus(row("a", { updatedAt: 200, seenAt: 100 }, "failed"))).toBe("failed");
    expect(sessionRowStatus(row("a", { updatedAt: 200, seenAt: 300 }, "failed"))).toBe("failed");
    expect(sessionRowStatus(row("a", { updatedAt: 200, seenAt: 100 }, "settled"))).toBe("unseen");
    expect(sessionRowStatus(row("a", { status: "running" }, "running"))).toBe("working");
    expect(sessionRowStatus(row("a", { status: "running" }, "failed"))).toBe("working");
    expect(sessionRowStatus(row("a", { updatedAt: 200, seenAt: 200 }, "settled"))).toBe("idle");
  });

  // Owner ruling 2026-10-23 (backend D278). Defects: a session whose turn ended over background
  // commands reads Working, finished or failed; one whose own subagents still run reads anything but Working.
  it("is background while only an ended turn's background commands run, and working while its subagents do", () => {
    expect(sessionRowStatus(row("a", { backgroundTasks: 2, updatedAt: 200, seenAt: 100 }, "settled"))).toBe("background");
    expect(sessionRowStatus(row("a", { backgroundTasks: 1, updatedAt: 200, seenAt: 200 }, "settled"))).toBe("background");
    expect(sessionRowStatus(row("a", { backgroundTasks: 1, updatedAt: 200, seenAt: 100 }, "failed"))).toBe("background");
    expect(sessionRowStatus(row("a", { backgroundTasks: 2, backgroundAgents: 1 }, "settled"))).toBe("working");
    expect(sessionRowStatus(row("a", { status: "running", backgroundTasks: 1 }, "running"))).toBe("working");
    expect(sessionRowStatus(row("a", { backgroundTasks: 1, needsInput: true }, "settled"))).toBe("needs");
    expect(sessionRowStatus(row("a", { backgroundTasks: 0, updatedAt: 200, seenAt: 200 }, "settled"))).toBe("idle");
  });

  // Owner ruling 2026-10-23. Defect: a turn ending into background commands moves the row out of the working group.
  it("places background with working", () => {
    expect(SESSION_STATUS_PRIORITY.background).toBe(SESSION_STATUS_PRIORITY.working);
  });
});

// Backend D276. Defects: a session whose message waits out its Undo window reads idle, finished
// or failed from an earlier turn, leaves the busy count, or moves when its turn starts.
describe("sending", () => {
  it("reads as sending under needs input and working, over background, failed, finished and idle", () => {
    expect(sessionRowStatus(row("a", { sending: true, updatedAt: 200, seenAt: 100 }, "failed"))).toBe("sending");
    expect(sessionRowStatus(row("a", { sending: true, updatedAt: 200, seenAt: 100 }, "settled"))).toBe("sending");
    expect(sessionRowStatus(row("a", { sending: true }))).toBe("sending");
    expect(sessionRowStatus(row("a", { sending: true, status: "running" }, "running"))).toBe("working");
    expect(sessionRowStatus(row("a", { sending: true, needsInput: true }))).toBe("needs");
    expect(sessionRowStatus(row("a", { sending: true, backgroundTasks: 1 }, "failed"))).toBe("sending");
    expect(sessionRowStatus(row("a", { sending: true, backgroundTasks: 1, backgroundAgents: 1 }))).toBe("working");
    expect(isSessionBusy(row("a", { sending: true }))).toBe(true);
    expect(isSessionBusy(row("a"))).toBe(false);
    expect(sessionRowIndicator("sending", 0, {})).toEqual({ kind: "sending", label: "Sending…" });
    expect(sessionRowIndicator("sending", 2, {})).toEqual({ kind: "working", label: "2 working..." });
  });

  it("keeps one working placement from tap through the turn the window lets go", () => {
    const rows = [row("other", { updatedAt: 2, status: "running" }), row("sent", { updatedAt: 1 })];
    let places: SessionPlaces = new Map();
    const indexes: (number | undefined)[] = [];
    for (const patch of [{ sending: true }, { sending: true, status: "running" as const }, { status: "running" as const }]) {
      Object.assign(rows[1], patch);
      if (!("sending" in patch)) delete rows[1].sending;
      const priority = (value: HostSessionSummary) => SESSION_STATUS_PRIORITY[sessionRowStatus(value)];
      const ordered = orderSessionsByPriority(rows, priority, places, undefined, 10);
      places = sessionPlaces(ordered, priority, places, undefined, 10);
      indexes.push(places.get("sent")?.index);
      expect(SESSION_STATUS_PRIORITY[sessionRowStatus(rows[1])]).toBe(SESSION_PRIORITY.working);
    }
    expect(new Set(indexes).size).toBe(1);
  });
});

// Defects: a row shows its time beside a status, words a status differently on the desktop and
// the iPhone, names its own turn or its background tasks while agents run under it, or lets
// working hide a request for the user.
describe("session order by activity", () => {
  const MINUTE = 60_000;
  const turn = (state: TurnState, startedAt: number, endedAt?: number, lastUserInputAt?: number) =>
    ({ runId: `run-${startedAt}`, state, startedAt, ...(endedAt === undefined ? {} : { endedAt }), ...(lastUserInputAt === undefined ? {} : { lastUserInputAt }) });
  const order = (rows: HostSessionSummary[]) =>
    orderSessionsByActivity(
      rows.map((session) => ({ id: session.id, activityAt: sessionActivityAt(session), session })),
      (entry) => SESSION_STATUS_PRIORITY[sessionRowStatus(entry.session)],
    ).map((entry) => entry.id);

  it("takes the latest of creation, the last turn's start and end, and the user's last input into it", () => {
    expect(sessionActivityAt(row("new", { createdAt: 5 }))).toBe(5);
    expect(sessionActivityAt(row("ran", { latestTurn: turn("settled", 10, 40, 20) }))).toBe(40);
    expect(sessionActivityAt(row("steered", { status: "running", latestTurn: turn("running", 10, undefined, 30) }))).toBe(30);
  });

  it("keeps a finished session in place when it is read", () => {
    const rows = [
      row("older", { updatedAt: 50 * MINUTE, latestTurn: turn("settled", 10 * MINUTE, 50 * MINUTE) }),
      row("finished", { updatedAt: 60 * MINUTE, latestTurn: turn("settled", 20 * MINUTE, 60 * MINUTE) }),
      row("working", { status: "running", updatedAt: 70 * MINUTE, latestTurn: turn("running", 70 * MINUTE) }),
    ];
    expect(order(rows)).toEqual(["working", "finished", "older"]);
    rows[1] = { ...rows[1], seenAt: 61 * MINUTE };
    expect(order(rows)).toEqual(["working", "finished", "older"]);
  });

  it("puts the newest finished session first and leaves an earlier unread one second", () => {
    const rows = [
      row("unread", { updatedAt: 60 * MINUTE, latestTurn: turn("settled", 20 * MINUTE, 60 * MINUTE) }),
      row("next", { status: "running", updatedAt: 65 * MINUTE, latestTurn: turn("running", 30 * MINUTE) }),
    ];
    expect(order(rows)).toEqual(["next", "unread"]);
    rows[1] = { ...rows[1], status: "idle", updatedAt: 90 * MINUTE, latestTurn: turn("settled", 30 * MINUTE, 90 * MINUTE) };
    expect(order(rows)).toEqual(["next", "unread"]);
    expect(sessionRowStatus(rows[1])).toBe("unseen");
  });

  it("does not move a working session as its agent writes", () => {
    const rows = [
      row("a", { status: "running", updatedAt: 10, latestTurn: turn("running", 10) }),
      row("b", { status: "running", updatedAt: 5, latestTurn: turn("running", 5) }),
    ];
    expect(order(rows)).toEqual(["a", "b"]);
    rows[1] = { ...rows[1], updatedAt: 999 };
    expect(order(rows)).toEqual(["a", "b"]);
  });

  describe("working rows hold their place", () => {
    const listing = (rows: HostSessionSummary[], previous: WorkingKeys) => {
      const priority = (entry: { session: HostSessionSummary }) => SESSION_STATUS_PRIORITY[sessionRowStatus(entry.session)];
      const held = holdWorkingPlaces(rows.map((session) => ({
        id: session.id, activityAt: sessionActivityAt(session), userInputAt: session.latestTurn?.lastUserInputAt, session,
      })), priority, previous);
      return { ids: orderSessionsByActivity(held.sessions, priority).map((entry) => entry.id), keys: held.keys };
    };

    it("keeps a working row in place through background work and a woken turn", () => {
      const rows = [
        row("top", { status: "running", latestTurn: turn("running", 30) }),
        row("lower", { status: "running", latestTurn: turn("running", 20) }),
      ];
      const first = listing(rows, new Map());
      expect(first.ids).toEqual(["top", "lower"]);
      rows[1] = { ...rows[1], status: "idle", backgroundTasks: 1, latestTurn: turn("settled", 20, 40) };
      const background = listing(rows, first.keys);
      expect(sessionRowStatus(rows[1])).toBe("background");
      expect(background.ids).toEqual(["top", "lower"]);
      rows[1] = { ...rows[1], status: "running", backgroundTasks: 0, latestTurn: turn("running", 50) };
      expect(listing(rows, background.keys).ids).toEqual(["top", "lower"]);
    });

    it("puts a session that starts working above the working rows and returns it to Idle when it ends", () => {
      const rows = [
        row("working", { status: "running", latestTurn: turn("running", 30) }),
        row("idle", { latestTurn: turn("settled", 1, 2) }),
      ];
      const first = listing(rows, new Map());
      expect(first.ids).toEqual(["working", "idle"]);
      rows[0] = { ...rows[0], status: "idle", backgroundTasks: 1, latestTurn: turn("settled", 30, 50) };
      rows[1] = { ...rows[1], status: "running", latestTurn: turn("running", 40) };
      const started = listing(rows, first.keys);
      expect(started.ids).toEqual(["idle", "working"]);
      expect(started.keys.get("idle")).toBe(40);
      rows[1] = { ...rows[1], status: "idle", latestTurn: turn("settled", 40, 60) };
      const ended = listing(rows, started.keys);
      expect(ended.ids).toEqual(["working", "idle"]);
      expect([...ended.keys.keys()]).toEqual(["working"]);
    });
  });
});

describe("sessionRowIndicator", () => {
  const idle = { status: "idle" as const };
  const running = { status: "running" as const };

  it("names its running agents over its own turn and its background tasks", () => {
    expect(sessionRowIndicator("working", 4, { ...running, backgroundTasks: 2 })).toEqual({ kind: "working", label: "4 working..." });
    expect(sessionRowIndicator("working", 1, idle)).toEqual({ kind: "working", label: "1 working..." });
    expect(sessionRowIndicator("idle", 2, idle)).toEqual({ kind: "working", label: "2 working..." });
  });

  it("says Working for its own turn and Background for an ended turn's background commands", () => {
    expect(sessionRowIndicator("working", 0, running)).toEqual({ kind: "working", label: "Working..." });
    expect(sessionRowIndicator("working", 0, { ...running, backgroundTasks: 2 })).toEqual({ kind: "working", label: "Working..." });
    expect(sessionRowIndicator("working", 0, { ...idle, backgroundTasks: 1 })).toEqual({ kind: "working", label: "Working..." });
    expect(sessionRowIndicator("background", 0, { ...idle, backgroundTasks: 1 })).toEqual({ kind: "background", label: "Background..." });
    expect(sessionRowIndicator("background", 0, { ...idle, backgroundTasks: 3 })).toEqual({ kind: "background", label: "Background..." });
    expect(sessionRowIndicator("background", 2, idle)).toEqual({ kind: "working", label: "2 working..." });
    expect(sessionRowIndicator("working", 0, idle)).toEqual({ kind: "working", label: "Working..." });
  });

  it("ranks needs input over working over failed over finished over draft over the time", () => {
    expect(sessionRowIndicator("needs", 3, { ...running, backgroundTasks: 1 })).toEqual({ kind: "needs", label: "Need approval" });
    expect(sessionRowIndicator("failed", 1, idle)).toEqual({ kind: "working", label: "1 working..." });
    expect(sessionRowIndicator("failed", 0, { ...idle, draft: true })).toEqual({ kind: "failed", label: "Failed" });
    expect(sessionRowIndicator("unseen", 0, { ...idle, draft: true })).toEqual({ kind: "unseen", label: "Done" });
    expect(sessionRowIndicator("idle", 0, { ...idle, draft: true })).toEqual({ kind: "draft", label: "Draft" });
    expect(sessionRowIndicator("idle", 0, idle)).toEqual({ kind: "time" });
  });
});

describe("groupSessions", () => {
  const projects: HostProject[] = [
    { id: "p2", cwd: "/tmp/b", name: "beta" },
    { id: "p1", cwd: "/tmp/a", name: "alpha" },
  ];
  const listed = projects.map((project) => ({ machine: "m1", project }));
  const on = (machine: string) => (session: HostSessionSummary) => ({ machine, session });
  const rows = [
    row("idle", { updatedAt: 900, seenAt: 900 }, "settled"),
    row("working", { status: "running", updatedAt: 50 }, "running"),
    row("unseen", { updatedAt: 40, seenAt: 10 }, "settled"),
    row("failed", { updatedAt: 30, seenAt: 30 }, "failed"),
    row("needs", { needsInput: true, updatedAt: 20 }, "running"),
    row("other", { projectId: "p2", updatedAt: 5 }),
    row("gone", { projectId: "p9", updatedAt: 5 }),
  ].map(on("m1"));
  const ids = (group: { rows: { session: { id: string } }[] }) => group.rows.map((r) => r.session.id);

  it("lists requests, then work, then idle sessions with unread finished ones among them by activity", () => {
    expect(groupSessions(rows, "priority", listed).map(group => [group.title, ids(group)])).toEqual([
      ["Needs you", ["needs", "failed"]],
      ["Working", ["working"]],
      ["Idle", ["idle", "unseen", "gone", "other"]],
    ]);
  });

  it("uses supplied placement within sections without changing pin membership", () => {
    const input = [row("a", { updatedAt: 1, pinned: true }), row("b", { updatedAt: 2, pinned: true }), row("c")].map(on("m1"));
    const groups = groupSessions(input, "priority", listed, { compare: (a, b) => a.session.id.localeCompare(b.session.id) });
    expect(groups.map(group => [group.key, ids(group)])).toEqual([["pinned", ["a", "b"]], ["idle", ["c"]]]);
  });

  it("groups by project in project order, then by status, then newest", () => {
    const groups = groupSessions(rows, "projects", listed);
    expect(groups.map((g) => [g.key, g.title, g.machine, g.projectId, g.project?.id])).toEqual([
      ["m1\np2", "beta", "m1", "p2", "p2"],
      ["m1\np1", "alpha", "m1", "p1", "p1"],
      ["m1\np9", "p9", "m1", "p9", undefined],
    ]);
    expect(ids(groups[1])).toEqual(["needs", "failed", "working", "idle", "unseen"]);
  });

  it("lists rows of folders the user never added in one headerless group, per machine, and plainly by priority", () => {
    // Equal project ids on two machines: only m2's copy is unlisted.
    const work = { id: "p1", cwd: "/tmp/agent-work", name: "agent-work", unlisted: true };
    const known = [...listed, { machine: "m2", project: work }, { machine: "m2", project: { id: "p3", cwd: "/tmp/c", name: "gamma", unlisted: true } }];
    const input = [
      ...rows.filter((r) => r.session.id === "idle" || r.session.id === "other"),
      ...[row("root", { projectId: "p1", needsInput: true, updatedAt: 10 }, "running"), row("other-root", { projectId: "p3", updatedAt: 9 })].map(on("m2")),
    ];
    const groups = groupSessions(input, "projects", known);
    expect(groups.map((g) => [g.key, g.title, g.headerless])).toEqual([
      ["m1\np2", "beta", undefined],
      ["m1\np1", "alpha", undefined],
      ["unlisted", "", true],
    ]);
    expect(groups[2].rows.map((r) => [r.machine, r.session.id])).toEqual([["m2", "root"], ["m2", "other-root"]]);
    expect(groupSessions(input, "priority", known).flatMap(ids)).toEqual(["root", "idle", "other", "other-root"]);
  });

  // Backend D276. Defects: a sending row matches no priority group and leaves the list until its
  // turn starts, or moves within Working when the turn starts; Undo strands it outside Idle.
  it("keeps a sending row listed in Working through its turn's start, and back in Idle after Undo", () => {
    const where = (sent: HostSessionSummary) => {
      const groups = groupSessions([row("other", { status: "running", updatedAt: 9 }), sent].map(on("m1")), "priority", listed);
      const group = groups.find(group => ids(group).includes("sent"));
      return [group?.title, group && ids(group).indexOf("sent")];
    };
    expect(where(row("sent", { updatedAt: 1, seenAt: 1 }, "settled"))).toEqual(["Idle", 0]);
    expect(where(row("sent", { updatedAt: 1, seenAt: 1, sending: true }, "settled"))).toEqual(["Working", 1]);
    expect(where(row("sent", { updatedAt: 1, status: "running" }, "running"))).toEqual(["Working", 1]);
    expect(where(row("sent", { updatedAt: 1, seenAt: 1 }, "settled"))).toEqual(["Idle", 0]);
  });

  it("groups by priority with failed rows under Needs you and empty groups left out", () => {
    const groups = groupSessions(rows.filter((r) => r.session.id !== "working"), "priority", listed);
    expect(groups.map((g) => [g.title, ids(g)])).toEqual([
      ["Needs you", ["needs", "failed"]],
      ["Idle", ["idle", "unseen", "gone", "other"]],
    ]);
  });

  // Owner ruling 2026-10-23. Defect: a row whose turn ended into background commands leaves the
  // Working group, or drops out of the priority view.
  it("keeps a background row in the Working group", () => {
    const input = [row("working", { status: "running", updatedAt: 1 }, "running"), row("background", { backgroundTasks: 1, updatedAt: 2 }, "settled")].map(on("m1"));
    expect(groupSessions(input, "priority", listed).map((g) => [g.title, g.status, ids(g)])).toEqual([["Working", "working", ["background", "working"]]]);
  });

  // Root D27. Defects: a pinned row shown twice (in Pinned and its group), Pinned not first, or
  // pinned rows still sorted to the top of their own group.
  it("pinned rows leave their groups for a Pinned group first, in both views", () => {
    const pinned = [...rows, ...[row("pin-a", { pinned: true, updatedAt: 1, seenAt: 1 }, "settled"), row("pin-b", { pinned: true, needsInput: true, projectId: "p2" }, "running")].map(on("m1"))];
    for (const view of ["projects", "priority"] as const) {
      const groups = groupSessions(pinned, view, listed);
      expect([groups[0].key, groups[0].title, groups[0].pinned, ids(groups[0])]).toEqual(["pinned", "Pinned", true, ["pin-b", "pin-a"]]);
      expect(groups.slice(1).flatMap(ids)).not.toContain("pin-a");
      expect(groups.slice(1).flatMap(ids)).not.toContain("pin-b");
    }
    expect(groupSessions(pinned, "projects", listed, { pinned: false }).flatMap(ids)).toContain("pin-a");
  });

  // Defect: grouping or ordering by the row's own status when the app passes another (a parent's over its agents).
  it("groups and orders by the status passed in", () => {
    const status = (r: { session: { id: string } }) => (r.session.id === "idle" ? "needs" : "idle");
    const groups = groupSessions(rows.slice(0, 3), "priority", listed, { status });
    expect(groups.map((g) => [g.title, ids(g)])).toEqual([
      ["Needs you", ["idle"]],
      ["Idle", ["working", "unseen"]],
    ]);
    expect(ids(groupSessions(rows.slice(0, 3), "projects", listed, { status })[0])).toEqual(["idle", "working", "unseen"]);
  });

  // Root E36, I-D3. Defects: equal project or session ids on two machines merged into one group or
  // row, or the machines' groups out of the order given.
  it("keeps equal ids on two machines apart, in the machine order given", () => {
    const both = [...rows.slice(0, 2), ...rows.slice(0, 2).map((r) => on("m2")(r.session))];
    const groups = groupSessions(both, "projects", [{ machine: "m2", project: projects[1] }, ...listed]);
    expect(groups.map((g) => [g.key, g.rows.map((r) => `${r.machine}:${r.session.id}`)])).toEqual([
      ["m2\np1", ["m2:working", "m2:idle"]],
      ["m1\np1", ["m1:working", "m1:idle"]],
    ]);
    expect(groupSessions(both, "priority", listed).map((g) => g.rows.map((r) => `${r.machine}:${r.session.id}`))).toEqual([
      ["m1:working", "m2:working"],
      ["m1:idle", "m2:idle"],
    ]);
  });
});

// Owner 2026-10-22: "Working agents are at the top". Defect: an agents list ranks finished agents
// above working ones, as the session list ranks finished unseen sessions, so agents nobody opens
// pile up above the ones still at work; or attention stops leading.
describe("AGENT_PRIORITY", () => {
  it("ranks attention, then work, then finished, then idle, with the session list's placement", () => {
    const agents = [
      { id: "idle", updatedAt: 5, group: AGENT_PRIORITY.idle },
      { id: "done", updatedAt: 4, group: AGENT_PRIORITY.done },
      { id: "working", updatedAt: 3, group: AGENT_PRIORITY.working },
      { id: "needs", updatedAt: 2, group: AGENT_PRIORITY.needs },
      { id: "working-old", updatedAt: 1, group: AGENT_PRIORITY.working },
    ];
    expect(orderSessionsByPriority(agents, (agent) => agent.group, new Map()).map((agent) => agent.id))
      .toEqual(["needs", "working", "working-old", "done", "idle"]);
    expect(AGENT_PRIORITY.needs).toBe(SESSION_PRIORITY.needs);
  });
});

// Plan 2026-10-26-minibot-polish, task 2.1. Defects: background commands with no running turn read
// as Working, the agent's own subagents read as background, an approval and a question collapse,
// or a stale list row outvotes the open session's live value.
describe("sessionHeaderStatus", () => {
  function live(patch: Partial<HostSession> = {}, session: Partial<HostSession["session"]> = {}): HostSession {
    return {
      app: "minibot", projectId: "p1", revision: 2, createdAt: 1, updatedAt: 100, status: "idle", ...patch,
      session: { id: "s", cwd: "/tmp/project-a", harness: "codex", model: "gpt-5", modelSettings: {}, runtimeMode: "supervised", title: "s", ...session },
    };
  }
  const attention = (kind: "approval" | "question" | "unknown") => ({ needsInput: true, attention: { kind, title: "Run tool" } });
  it.each<[string, HostSessionSummary | undefined, HostSession | undefined, string]>([
    ["no row and no value", undefined, undefined, "idle"],
    ["an idle row", row("s"), undefined, "idle"],
    ["a settled turn not seen yet", row("s", { seenAt: 1 }, "settled"), undefined, "idle"],
    ["a running turn", row("s", { status: "running" }, "running"), undefined, "working"],
    ["the agent's subagents after its turn", row("s", { backgroundTasks: 2, backgroundAgents: 1 }, "settled"), undefined, "working"],
    ["background commands after a settled turn", row("s", { backgroundTasks: 1 }, "settled"), undefined, "background"],
    ["a message in its Undo window", row("s", { sending: true }), undefined, "working"],
    ["a pending approval", row("s", { status: "running", ...attention("approval") }, "running"), undefined, "approval"],
    ["a pending question", row("s", { status: "running", ...attention("question") }, "running"), undefined, "question"],
    ["an attention kind this build doesn't know", row("s", attention("unknown")), undefined, "approval"],
    ["a failed turn", row("s", {}, "failed"), undefined, "failed"],
    ["a failed turn whose commands still run", row("s", { backgroundTasks: 1 }, "failed"), undefined, "background"],
    ["a live running turn over an idle row", row("s"), live({ status: "running" }, { busy: true }), "working"],
    ["a live settled turn over a running row", row("s", { status: "running" }, "running"), live({}, { backgroundTasks: ["npm test"] }), "background"],
    ["live subagents with no row", undefined, live({}, { backgroundTasks: ["Review"], backgroundAgents: 1 }), "working"],
  ])("%s", (_case, summary, value, expected) => {
    expect(sessionHeaderStatus(summary, value)).toBe(expected);
  });
});
