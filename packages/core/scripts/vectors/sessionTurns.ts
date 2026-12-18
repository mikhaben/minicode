import type { Block, CompactionOrigin, HostSession, Session, TurnState } from "@minicode/protocol";
import { compactionLine } from "../../src/compact";
import { activeRun, approvalRequest, approvals, planCancel, runningTurnHarness, waitingRequests } from "../../src/sessionRequests";
import { groupTurns, openRequest, turnStatus, turnsOfSession, type Turn } from "../../src/sessionTurns";
import { hostSession } from "./hostSession";

const vectorFile = (cases: { input: unknown; output: unknown }[]) => `${JSON.stringify(cases, null, 2)}\n`;

const APPROVAL_BLOCKS: { block: Block; runId?: string; cwd: string }[] = [
  { block: { role: "approval", id: "a1", text: "Run pnpm check", requestId: "r1" }, runId: "run-1", cwd: "/p" },
  { block: { role: "approval", id: "a2", text: "Edit", requestId: "r2", decided: "deny" }, cwd: "/p" },
  { block: { role: "tool", id: "t1", title: "Bash", kind: "execute", detail: "  pnpm test  ", approval: { requestId: "r3" } }, runId: "run-1", cwd: "/p" },
  { block: { role: "tool", id: "t2", title: "Shell", kind: "execute", preview: { kind: "shell", command: "rm -rf build" }, approval: { requestId: "r4" } }, cwd: "/p" },
  { block: { role: "tool", id: "t3", title: "Edit", kind: "edit", preview: { kind: "write", path: "/p/src/x.ts" }, approval: { requestId: "r5" } }, cwd: "/p" },
  { block: { role: "tool", id: "t4", title: "Write", kind: "edit", preview: { kind: "write", fileName: "x.ts" }, approval: { requestId: "r6" } }, cwd: "/p" },
  { block: { role: "tool", id: "t5", title: "mcp__github__create_issue", kind: "other", approval: { requestId: "r7" } }, cwd: "/p" },
  { block: { role: "tool", id: "t6", title: "Read", kind: "read", preview: { kind: "read", path: "/p/a.md" }, approval: { requestId: "r8", decided: "allow" } }, runId: "", cwd: "/p" },
  { block: { role: "tool", id: "t7", title: "Bash", kind: "execute", detail: "   ", approval: { requestId: "r9" } }, cwd: "/p" },
  { block: { role: "tool", id: "t8", title: "Read", kind: "read" }, cwd: "/p" },
  { block: { role: "user", id: "u1", text: "hi" }, cwd: "/p" },
];

const QUESTION = { requestId: "q", questions: [{ id: "pick", prompt: "Which?", multiSelect: false, allowCustom: true, options: [{ id: "a", label: "Yes" }, { id: "b", label: "No" }] }] };
const turnUser = (id: string, runId: string, state: TurnState, extra: Partial<Extract<Block, { role: "user" }>> = {}): Block => ({ role: "user", id, text: id, turn: { runId, state }, ...extra });
const approvalBlock = (id: string, requestId: string, decided?: "allow" | "deny"): Block => ({ role: "approval", id, text: `Allow ${id}`, requestId, ...(decided ? { decided } : {}) });
const live = (blocks: Block[], patch: Partial<HostSession> = {}, session: Partial<HostSession["session"]> = {}): HostSession => ({ ...hostSession(1, blocks, session), ...patch });

const REQUEST_SESSIONS: { name: string; session: HostSession }[] = [
  { name: "a running turn with approvals and a question", session: live([
    turnUser("u1", "run-1", "settled"), approvalBlock("a1", "r1", "allow"), approvalBlock("a0", "r0"),
    turnUser("u2", "run-2", "running", { turnModel: { harness: "codex", id: "gpt", name: "GPT" } }),
    { role: "tool", id: "t1", title: "Bash", kind: "execute", detail: "pnpm test", approval: { requestId: "r2" } },
    approvalBlock("a2", "r3"),
  ], { runId: "run-2" }, { busy: true, pendingQuestion: QUESTION }) },
  { name: "idle with background work", session: live([turnUser("u1", "run-1", "settled")], { status: "idle" }, { backgroundTasks: ["sleep 100"] }) },
  { name: "a settled last turn", session: live([turnUser("u1", "run-1", "settled"), approvalBlock("a1", "r1")], { runId: "run-1" }) },
  { name: "busy without a recorded turn", session: live([{ role: "user", id: "u1", text: "go" }, approvalBlock("a1", "r1")], { runId: "r" }, { busy: true }) },
  { name: "a steer inside the running turn", session: live([
    turnUser("u1", "run-1", "running"), { role: "assistant", id: "x1", text: "working" },
    { role: "user", id: "s1", text: "also this" }, approvalBlock("a1", "r1"),
  ], { runId: "run-1" }, { busy: true }) },
  { name: "a draft after a settled turn", session: live([turnUser("u1", "run-1", "settled"), { role: "user", id: "d1", text: "later", draft: true }], { status: "idle" }) },
  { name: "a question only", session: live([turnUser("u1", "run-1", "submitted")], { runId: "run-1" }, { busy: true, pendingQuestion: QUESTION }) },
  { name: "only decided approvals", session: live([turnUser("u1", "run-1", "running"), approvalBlock("a1", "r1", "allow"), approvalBlock("a2", "r2", "deny")], { runId: "run-1" }, { busy: true }) },
  { name: "a draft inside a running turn", session: live([turnUser("u1", "run-1", "running"), { role: "user", id: "d1", text: "later", draft: true }, approvalBlock("a1", "r1")], { runId: "run-1" }, { busy: true }) },
  { name: "busy and empty", session: live([], {}, { busy: true }) },
  { name: "busy and empty with a question", session: live([], {}, { busy: true, pendingQuestion: QUESTION }) },
];

const TURN_BASE: Session = { id: "s", cwd: "/w", harness: "claude", model: "claude:opus-5-5", modelSettings: {}, runtimeMode: "supervised", title: "T" };
const turnSession = (blocks: Block[], patch: Partial<Session> = {}): Session => ({ ...TURN_BASE, blocks, ...patch });
const ASK: Block = { id: "ask", role: "user", text: "Build it", turn: { runId: "r", state: "running" }, startedAt: 1000 };
const STEER: Block = { id: "steer", role: "user", text: "Use the small variant", acceptedAt: 2000 };
const STEERED: Block[] = [ASK, { id: "a1", role: "assistant", text: "Starting." }, { id: "t1", role: "tool", title: "Read", kind: "read" }, STEER, { id: "a2", role: "assistant", text: "Switched to the small variant.", streaming: true }];
const OUTCOME = { version: 1, kind: "outcome" as const, status: "settled" as const, from: "child", to: "s", body: "Fixed." };
const TASK = { version: 1, kind: "task" as const, from: "s", to: "child", body: "Fix it.", automation: { id: "auto", name: "Nightly" } };
const COMPACT = (state: TurnState, extra: Partial<Extract<Block, { role: "user" }>> = {}): Block => ({ id: "c", role: "user", text: "/compact", turn: { runId: "rc", state }, startedAt: 2000, compaction: { origin: "automatic" }, ...extra });
const SETTLED_ASK: Block = { id: "u", role: "user", text: "Go", turn: { runId: "r", state: "settled" }, startedAt: 1000, durationMs: 4200, turnModel: { harness: "codex", id: "gpt-5", name: "GPT-5" } };
const REPLY: Block = { id: "a", role: "assistant", text: "Done." };

const TURN_SESSIONS: { name: string; session: Session }[] = [
  { name: "empty", session: turnSession([]) },
  { name: "a stopped turn never sent", session: turnSession([{ id: "u", role: "user", text: "Original request", turn: { runId: "r", state: "stopped" } }]) },
  { name: "a stopped turn the harness took", session: turnSession([{ id: "u", role: "user", text: "Go", turn: { runId: "r", state: "stopped", acceptedAt: 5 } }, REPLY]) },
  { name: "a note anchors on the last text", session: turnSession([
    { id: "u", role: "user", text: "Plan it", turn: { runId: "r", state: "settled" } },
    { id: "a1", role: "assistant", text: "First thoughts" }, { id: "t1", role: "tool", title: "Read", kind: "read" },
    { id: "k1", role: "tasks", text: "The tasks", items: [] }, { id: "a2", role: "assistant", text: "  \n " },
  ]) },
  { name: "a running turn before its first block", session: turnSession([{ id: "u", role: "user", text: "Go", turn: { runId: "r", state: "running" }, startedAt: 1000 }], { busy: true }) },
  { name: "a running turn asks a question", session: turnSession([{ id: "u", role: "user", text: "Go", turn: { runId: "r", state: "running" }, startedAt: 1000 }], { busy: true, pendingQuestion: QUESTION }) },
  { name: "a steer splits the running turn", session: turnSession(STEERED, { busy: true }) },
  { name: "a steer in a settled turn", session: turnSession([{ ...ASK, turn: { runId: "r", state: "settled" } }, ...STEERED.slice(1, 4), { ...STEERED[4], streaming: false }]) },
  { name: "a second pending steer", session: turnSession([...STEERED.slice(0, 4), { ...STEER, id: "pending", acceptedAt: undefined, dispatchedAt: 9000 }, STEERED[4]], { busy: true }) },
  { name: "legacy messages and a draft", session: turnSession([{ id: "old-1", role: "user", text: "One" }, { id: "old-a", role: "assistant", text: "A" }, { id: "old-2", role: "user", text: "Two" }, { id: "draft", role: "user", text: "Not sent", draft: true }]) },
  { name: "a running compaction", session: turnSession([SETTLED_ASK, REPLY, COMPACT("running")], { busy: true }) },
  { name: "a settled compaction with a status line", session: turnSession([SETTLED_ASK, REPLY, COMPACT("settled"), { id: "s1", role: "system", text: "Compacted context" }]) },
  { name: "an unmarked compact command", session: turnSession([SETTLED_ASK, REPLY, COMPACT("settled", { compaction: undefined }), { id: "b", role: "assistant", text: "Ok." }]) },
  { name: "a compaction with instructions", session: turnSession([SETTLED_ASK, REPLY, COMPACT("settled", { text: "/compact keep the API notes", compaction: { origin: "user" } })]) },
  { name: "reports and tasks between sessions", session: turnSession([
    { id: "ask", role: "user", text: "Fix it with an agent.", turn: { runId: "run-1", state: "settled" }, startedAt: 1 },
    { id: "plan", role: "assistant", text: "Started an agent." },
    { id: "report", role: "user", text: "<minicode kind=\"outcome\">\nFixed.\n</minicode>", agentMessages: [OUTCOME], turn: { runId: "run-2", state: "settled" }, startedAt: 2 },
    { id: "reply", role: "assistant", text: "The agent fixed it." },
    { id: "sent", role: "user", text: "<minicode kind=\"task\">\nFix it.\n</minicode>", agentMessages: [OUTCOME, TASK], turn: { runId: "run-3", state: "settled" }, startedAt: 3 },
  ]) },
  { name: "a wake over background work", session: turnSession([SETTLED_ASK, REPLY, { id: "w", role: "user", text: "", wake: { reason: "background", summary: "Tests failed" }, turn: { runId: "rw", state: "settled" }, startedAt: 5000 }, { id: "f", role: "assistant", text: "Fixed." }], { backgroundTasks: ["Review the change", "pnpm dev"], backgroundAgents: 1 }) },
  { name: "an empty wake", session: turnSession([SETTLED_ASK, REPLY, { id: "w", role: "user", text: "", wake: { reason: "fallback" }, turn: { runId: "rw", state: "settled" } }]) },
  { name: "an earlier open subagent call", session: turnSession([
    { id: "u1", role: "user", text: "Explore", turn: { runId: "r1", state: "settled" }, startedAt: 1000 },
    { id: "stale", role: "tool", title: "Task: explore the store", kind: "task", status: "in_progress" },
    { id: "u2", role: "user", text: "Now fix it", turn: { runId: "r2", state: "running" }, startedAt: 2000 },
    { id: "t", role: "reasoning", text: "Checking the store." },
  ], { busy: true }) },
  { name: "a failed turn with its error and an interrupt", session: turnSession([
    { id: "u", role: "user", text: "Go", turn: { runId: "r", state: "failed", error: "Claude exited" }, startedAt: 1000 },
    { id: "i", role: "system", text: "Interrupted by quit", notice: "interrupt" },
    { id: "e0", role: "system", text: "Earlier error", notice: "error" },
    { id: "e1", role: "system", text: "The harness did not start", notice: "error", startTimedOut: true },
  ]) },
  { name: "a failed turn without words", session: turnSession([{ id: "u", role: "user", text: "Go", turn: { runId: "r", state: "failed", error: "" } }]) },
  { name: "a settled turn with an error notice", session: turnSession([SETTLED_ASK, { id: "e", role: "system", text: "Rate limited", notice: "error" }, { id: "x", role: "system", text: "Sign in again", authRequired: true }, REPLY]) },
  { name: "a notice between two replies", session: turnSession([SETTLED_ASK, { id: "a1", role: "assistant", text: "Starting." }, { id: "e", role: "system", text: "Overloaded, retrying", notice: "error" }, { id: "a2", role: "assistant", text: "Done." }, { id: "i", role: "system", text: "Interrupted by quit", notice: "interrupt" }]) },
  { name: "a failed steered turn with its notice and failure after the steer", session: turnSession([
    { ...ASK, turn: { runId: "r", state: "failed", error: "Claude exited" } }, STEERED[1], { id: "e0", role: "system", text: "Overloaded, retrying", notice: "error" }, STEERED[2], STEER,
    { id: "a2", role: "assistant", text: "Switched." }, { id: "i", role: "system", text: "Interrupted by quit", notice: "interrupt" }, { id: "e1", role: "system", text: "The harness crashed", notice: "error" },
  ]) },
  { name: "a running turn retrying at a limit", session: turnSession([{ id: "u", role: "user", text: "Go", turn: { runId: "r", state: "running" } }, { id: "r1", role: "reasoning", text: "" }], { busy: true, providerRetry: "  Retrying in 30 s  ", usageLimit: { resetsAt: 9000, resumeAtReset: true } }) },
  { name: "an idle session at its usage limit", session: turnSession([SETTLED_ASK, REPLY, { id: "u2", role: "user", text: "More", turn: { runId: "r2", state: "settled" } }], { usageLimit: { resetsAt: 9000, resumeAtReset: false } }) },
  { name: "tasks, images and prose parts", session: turnSession([
    { id: "u", role: "user", text: "Go", turn: { runId: "r", state: "running" } },
    { id: "a1", role: "assistant", text: "One." }, { id: "a2", role: "assistant", text: "Two." },
    { id: "k0", role: "tasks", text: "Unknown", items: [{ text: "?", status: "unknown" as never }] },
    { id: "k1", role: "tasks", text: "Plan", items: [{ text: "Step", status: "in_progress" }] },
    { id: "a3", role: "assistant", text: "Three.", streaming: true }, { id: "vis", role: "visual", title: "Gate time", revision: 1, blocks: [{ kind: "callout", tone: "note", text: "Down 48s." }] },
    { id: "img", role: "image", image: { blobId: "b", name: "chart.png", mimeType: "image/png", size: 10 } },
    { id: "a4", role: "assistant", text: "Four.\r\nEnd", streaming: true },
    { id: "unknown", role: "future" } as unknown as Block,
  ], { busy: true }) },
  { name: "approvals in the running turn", session: turnSession([
    turnUser("u1", "run-1", "running"),
    { role: "tool", id: "t1", title: "Bash", kind: "execute", detail: "pnpm test", approval: { requestId: "r2" } },
    approvalBlock("a2", "r3", "allow"),
  ], { busy: true }) },
  { name: "only decided approvals in the last turn", session: turnSession([turnUser("u1", "run-1", "settled"), approvalBlock("a1", "r1", "deny")]) },
  { name: "assistant text before any message", session: turnSession([{ id: "a0", role: "assistant", text: "Hello." }, { id: "u", role: "user", text: "Hi" }]) },
];

const turnShape = (turn: Turn): unknown => {
  if (turn.kind === "user") {
    return { kind: "user", id: turn.id, local: !!turn.local, block: turn.block.id, copyText: turn.copyText, noteBlockId: turn.noteBlockId, envelope: turn.envelope ?? null };
  }
  return {
    kind: "agent", id: turn.id, state: turn.state, continuation: !!turn.continuation, continues: !!turn.continues,
    harness: turn.harness, model: turn.model, modelName: turn.modelName ?? null, startedAt: turn.startedAt ?? null, durationMs: turn.durationMs ?? null,
    runId: turn.runId ?? null, user: turn.user?.id ?? null,
    parts: turn.parts.map((part) => part.kind === "markdown" ? { kind: part.kind, id: part.id, text: part.text, streaming: part.streaming } : { kind: part.kind, id: part.id }),
    streaming: turn.streaming, copyText: turn.copyText, noteBlockId: turn.noteBlockId ?? null,
    request: turn.request ?? null, requestOpen: !!turn.requestOpen, background: turn.background ?? null, wake: turn.wake ?? null, limit: turn.limit ?? null,
    retry: turn.retry ?? null, error: turn.error ?? null, notices: turn.notices ?? [], authRequired: !!turn.authRequired, compact: !!turn.compact,
    blocks: turn.blocks.map((block) => block.id), workBlocks: turn.workBlocks?.map((block) => block.id) ?? null, status: turnStatus(turn),
  };
};

const COMPACTION_LINES: { origin: CompactionOrigin; state?: TurnState; live: boolean }[] = [
  { origin: "automatic", state: "settled", live: false }, { origin: "user", state: "settled", live: false },
  { origin: "unknown", state: "settled", live: false }, { origin: "automatic", state: "running", live: false },
  { origin: "user", state: "submitted", live: false }, { origin: "automatic", state: "failed", live: false },
  { origin: "automatic", state: "stopped", live: false }, { origin: "user", state: "interrupted", live: false },
  { origin: "automatic", state: "unknown", live: false }, { origin: "automatic", state: "idle", live: false },
  { origin: "automatic", live: false }, { origin: "user", live: true }, { origin: "user", state: "idle", live: true },
  { origin: "user", state: "settled", live: true },
];

export const SESSION_TURN_VECTORS: Record<string, () => string> = {
  "requests/approval-request": () =>
    vectorFile(APPROVAL_BLOCKS.map((input) => ({ input, output: approvalRequest(input.block, input.runId, input.cwd) ?? null }))),
  "requests/session": () =>
    vectorFile(REQUEST_SESSIONS.map(({ name, session }) => ({
      input: { name, session },
      output: {
        activeRun: activeRun(session) ?? null,
        approvals: approvals(session),
        waiting: waitingRequests(session),
        cancel: planCancel(session, false) ?? null,
        cancelAll: planCancel(session, true) ?? null,
        harness: runningTurnHarness(session) ?? null,
        open: openRequest(turnsOfSession(session.session)) ?? null,
      },
    }))),
  "session-turns/group": () =>
    vectorFile(TURN_SESSIONS.map(({ name, session }) => ({
      input: { name, session },
      output: { turns: groupTurns(session.blocks ?? [], session).map(turnShape), open: openRequest(groupTurns(session.blocks ?? [], session)) ?? null },
    }))),
  "session-turns/compaction-line": () =>
    vectorFile(COMPACTION_LINES.map((input) => ({
      input,
      output: compactionLine({ text: "/compact", compaction: { origin: input.origin }, ...(input.state ? { turn: { state: input.state } } : {}) }, input.live) ?? null,
    }))),
};
