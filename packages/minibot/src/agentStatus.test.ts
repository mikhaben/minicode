import type { AgentMessage, HostSession, HostSessionSummary, Session, WatchedSessions } from "@minicode/protocol";
import { DONE_HELD_MS, turnsOfSession, type AgentTurnView } from "@minicode/core";
import { agentStatus, conversationStatus, readAgentStatus, readFinish, sessionAgentStatus, sessionReadFields, turnAgentStatus, subagentPanel, agentReceipts } from "./index";

const session: Session = {
  id: "child", cwd: "/synthetic", title: "Child", harness: "claude", model: "claude:opus", modelSettings: {}, runtimeMode: "supervised", busy: false,
  blocks: [
    { id: "u", role: "user", text: "Read it", turn: { runId: "previous", state: "settled" } },
    { id: "t", role: "tool", title: "Read", kind: "read", status: "completed" },
  ],
};

test("a running watched row uses live activity words even when its followed turn is settled", () => {
  expect(sessionAgentStatus({ status: "running" }, session)).toMatchObject({ kind: "running", tone: "run", work: { label: "Reading file…", live: true, wave: true } });
});

test("a waiting row wins over a followed child's activity", () => {
  expect(sessionAgentStatus({ status: "running", needsInput: true }, session)).toMatchObject({ tone: "need", work: { label: "Waiting for approval…", wave: false } });
});

test("a background row uses its child's titles or count fallback, never Done", () => {
  expect(agentStatus({ backgroundTasks: 1 }).work.label).toBe("Background command…");
  expect(sessionAgentStatus({ backgroundTasks: 1 }, { ...session, backgroundTasks: ["pnpm dev"] }).work.label).toBe("Background command · pnpm dev…");
});

test("done, stopped, failed and sending keep distinct tones without inventing a sending wave", () => {
  expect(["settled", "stopped", "failed"].map(state => agentStatus({ latestTurn: { runId: "r", state: state as "settled" | "stopped" | "failed" } }).tone)).toEqual(["done", "stopped", "failed"]);
  expect(agentStatus({ sending: true })).toMatchObject({ kind: "sending", tone: "run", work: { label: "Sending…", wave: false } });
});

test("a finished turn's status is its work summary", () => {
  const blocks = Array.from({ length: 4 }, (_, i) => ({ id: `t${i}`, role: "tool" as const, kind: "execute", title: "Run", status: "completed" }));
  const turn: AgentTurnView = { kind: "agent", id: "agent:u", state: "done", harness: "claude", model: "opus", blocks, parts: [], streaming: false, copyText: "" };
  expect(turnAgentStatus(turn)).toMatchObject({ work: { label: "Ran 4 commands", live: false } });
  expect(agentStatus({ latestTurn: { runId: "r", state: "settled" } }).work.label).toBe("Done");
});

test("streaming and requests still expose their turn signature", () => {
  const turn = turnsOfSession({ ...session, busy: true, blocks: [{ id: "u", role: "user", text: "Go", turn: { runId: "r", state: "running" } }, { id: "a", role: "assistant", text: "Hello", streaming: true }] }).find((item): item is AgentTurnView => item.kind === "agent")!;
  expect(turnAgentStatus(turn)).toMatchObject({ kind: "running", work: { live: true } });
  expect(turnAgentStatus({ ...turn, requestOpen: true, request: { kind: "approval", requestId: "q", title: "Allow?" }, blocks: [{ id: "q", role: "approval", requestId: "q", text: "Allow?" }] })).toMatchObject({ tone: "need", work: { label: "Waiting for approval…", wave: false } });
});

test("a receipt keeps its recorded outcome after its sender resumes", () => {
  const message: AgentMessage = { version: 1, from: "child", to: "home", kind: "outcome", status: "settled", body: "Done." };
  const home: HostSession = { projectId: "p", revision: 1, status: "idle", createdAt: 0, updatedAt: 0, session };
  const watching: WatchedSessions = { sessions: [{ sessionId: "child", relation: "child", reports: true, row: { title: "Child", projectId: "p", createdAt: 1, status: "idle", harness: "claude", modelSettings: {}, latestTurn: { runId: "r", state: "settled" } } }] };
  const before = agentReceipts({ agentMessages: [message] }, subagentPanel(home, watching))![0]!;
  const panel = subagentPanel(home, { sessions: watching.sessions.map(item => ({ ...item, row: { ...item.row!, status: "running", latestTurn: { runId: "next", state: "running" } } })) });
  const receipt = agentReceipts({ agentMessages: [message] }, panel)![0]!;
  expect(receipt.view).toMatchObject({ tone: "done", outcome: "done", work: { label: "Done", live: false, wave: false } });
  expect(receipt.view).toEqual(before.view);
});

// Owner, 2026-10-28: a header shows the live step while its turn runs, then the list row's short words. Defects: a finished
// turn's work summary in the header, or a steer being sent hiding the running turn's step behind a generic one.
test("a conversation header shows the running step, the row's words once the turn ends, and Sending only between turns", () => {
  const work = [{ id: "u", role: "user" as const, text: "Run it", startedAt: 1, turn: { runId: "r", state: "running" as const } }, { id: "t", role: "tool" as const, title: "pnpm test", kind: "execute", status: "in_progress" }];
  const value = (busy: boolean, extra: Partial<Session> = {}) => ({ projectId: "p", revision: 1, status: busy ? "running" : "idle", createdAt: 0, updatedAt: 0, session: { ...session, busy, blocks: work, ...extra } }) as HostSession;
  const steer = { sending: [{ id: "s", method: "steer" as const, text: "Also lint", until: 10 }] };
  expect(conversationStatus(undefined, value(true)).work.label).toBe("Running command…");
  expect(conversationStatus(undefined, value(true, steer)).work.label).toBe("Running command…");
  expect(conversationStatus(undefined, value(false, steer)).work.label).toBe("Sending…");
  expect(conversationStatus({ latestTurn: { runId: "r", state: "failed" } } as HostSessionSummary, value(false)).work.label).toBe("Failed");
});

describe("readAgentStatus", () => {
  const ended = 10_000;
  const finished = { status: "idle" as const, latestTurn: { runId: "r", state: "settled" as const, endedAt: ended }, updatedAt: ended };
  const view = agentStatus(finished);

  test("the shared hold is Minicode's orb morph into Done plus its hold: 0.75 s + 1.4 s (EndOrb.tsx MORPH and DONE_HOLD, desktop orb track.rs HOLD)", () => {
    expect(DONE_HELD_MS).toBe((0.75 + 1.4) * 1000);
  });

  test("an unread finished session stays Done (defect: an unread finished session drops to Idle before anyone opened it)", () => {
    for (const seenAt of [undefined, null, ended - 1]) {
      expect(readFinish(view, { ...finished, seenAt })).toBe(false);
      expect(readAgentStatus(view, { ...finished, seenAt })).toMatchObject({ tone: "done", work: { label: "Done" } });
    }
  });

  test("a read finish rests as Idle by the machine's own update and seen times, with or without a recorded end (defect: Done stays forever once read, the owner's report)", () => {
    for (const row of [{ ...finished, seenAt: ended + 5 }, { status: "idle" as const, latestTurn: { runId: "r", state: "settled" as const }, updatedAt: 5, seenAt: 6 }]) {
      expect(readFinish(agentStatus(row), row)).toBe(true);
      expect(readAgentStatus(agentStatus(row), row)).toMatchObject({ kind: "quiet", tone: "quiet", work: { label: "Idle", live: false } });
    }
  });

  test("only a finished outcome rests; working, waiting and failed rows keep their words (defect: the read rule hides work, a request, a failure or Answered/Stopped wording while unread)", () => {
    const read = { seenAt: ended + 5, updatedAt: ended };
    for (const row of [{ status: "running" as const }, { needsInput: true }, { backgroundTasks: 1 }, { latestTurn: { runId: "r", state: "failed" as const, endedAt: ended } }]) {
      const shown = agentStatus(row);
      expect(readAgentStatus(shown, { ...row, ...read })).toBe(shown);
    }
    const answered = { ...finished, latestTurn: { ...finished.latestTurn, provenance: { initiatedBy: { kind: "user" as const }, exchangeId: "u" } } };
    const stopped = { ...finished, latestTurn: { runId: "r", state: "stopped" as const, endedAt: ended, stoppedBy: { kind: "user" as const } } };
    for (const row of [answered, stopped]) {
      expect(readAgentStatus(agentStatus(row), { ...row, seenAt: null }).tone).not.toBe("quiet");
      expect(readAgentStatus(agentStatus(row), { ...row, seenAt: ended + 5 }).tone).toBe("quiet");
    }
  });

  test("an open copy's later seen mark and update win over the list row's (defect: an open conversation's newer mark or end is ignored for its stale list row)", () => {
    expect(sessionReadFields({ updatedAt: 5, seenAt: 1 }, { updatedAt: 9, seenAt: 12 })).toEqual({ updatedAt: 9, seenAt: 12 });
    expect(sessionReadFields({ updatedAt: 5, seenAt: 7 }, { updatedAt: 3, seenAt: undefined })).toEqual({ updatedAt: 5, seenAt: 7 });
    expect(sessionReadFields(undefined, undefined)).toEqual({});
  });
});
