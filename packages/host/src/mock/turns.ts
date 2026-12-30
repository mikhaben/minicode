import { isKnownBlock, type Actor, type AgentMessage, type Attachment, type AutomationSender, type SendingMessage, type SendingMethod, type CommandReceipt, type Compaction, type HostSession, type KnownBlock, type PendingQuestion, type QuestionReply, type QueuedMessage, type Session, type SessionMessage, type SettingChange2, type TurnHandoff, type TurnState } from "@minicode/protocol";
import type { MockContext, MockDomain } from "./state";
import { advanceSessionList, chatForm, publishSession, sessionMascot, sessionSummary } from "./domains/sessions";
import { publishPins } from "./domains/pins";
import { recordCheckpointEdit } from "./domains/checkpoints";
import { bindSessionBlobs, releaseSessionBlobs, unbindAndKeepSessionBlobs } from "./domains/blobs";
import { checkLimit, HostError } from "../errors";
import { usageDomain } from "./domains/usage";
import { refreshWatching } from "./domains/agents";
import { envelope } from "./agentEnvelope";
import { keepRunTitles, pauseDeliveries } from "./domains/automations";
import { objectiveTexts } from "./domains/objectives";
import { removeFolderMembers } from "./domains/folders";
import type { TurnGate, TurnScript } from "./turnScript";

export type TurnEvent = { sessionId: string; runId: string; kind: "waiting_approval" | "waiting_answer" | "settled" | "failed" | "stopped" | "discarded" };
type Turn = { runId: string; userId: string; text: string; phase: number; gate?: TurnGate; script?: TurnScript; choice?: string; cancelTimer: () => void };
declare module "./state" { interface MockSlices { turns: Map<string, Turn>; turnListeners: Set<(event: TurnEvent) => void>; usageResumes: Map<string, () => void>; usageLookups: Map<string, string | null | undefined>; usageSpent: Map<string, number> } }

/** When the session's spent window resets, from its folder's served usage, as the daemon's resets.rs reads it. */
function exhaustedReset(ctx: MockContext, session: HostSession): number | undefined {
  const provider = session.session.harness;
  if (provider !== "claude" && provider !== "codex") return undefined;
  const result = usageDomain.methods["usage.get"](ctx, { source: { kind: "place", provider, placeId: "default" } });
  const windows = result.kind === "fetch" ? result.usage.windows : [];
  const times = windows.filter(window => window.usedPercent >= 100 && window.resetsAt != null).map(window => window.resetsAt!);
  return times.length ? Math.max(...times) : undefined;
}

/** The daemon's usage_resume.rs deadline and continuation, owned by the mock scheduler. */
export function trackUsageResume(ctx: MockContext, session: HostSession) {
  const id = session.session.id, waits = ctx.slice("usageResumes"), lookups = ctx.slice("usageLookups");
  waits.get(id)?.();
  waits.delete(id);
  const limit = session.session.usageLimit;
  if (!limit) { lookups.delete(id); ctx.slice("usageSpent").delete(id); return; }
  if (session.status === "running" || session.session.busy) return;
  if (limit.resetsAt == null && (!lookups.has(id) || lookups.get(id) !== session.runId)) {
    lookups.set(id, session.runId);
    try {
      const reset = exhaustedReset(ctx, session);
      if (reset !== undefined) {
        limit.resetsAt = reset;
        saveSession(ctx, session, false);
        return;
      }
    } catch { /* An unavailable account leaves the reset unknown. */ }
  }
  if (!limit.resumeAtReset || limit.resetsAt == null || session.archived) { ctx.slice("usageSpent").delete(id); return; }
  if (ctx.slice("usageSpent").get(id) === limit.resetsAt) return;
  const due = limit.resetsAt + 60_000;
  waits.set(id, ctx.scheduler.setTimeout(() => {
    waits.delete(id);
    const current = ctx.slice("sessions").get(id);
    if (!current || current.archived || current.status === "running" || current.session.busy || !current.session.usageLimit?.resumeAtReset || current.session.usageLimit.resetsAt !== limit.resetsAt) return;
    if (ctx.scheduler.now() < due) { trackUsageResume(ctx, current); return; }
    ctx.slice("usageSpent").set(id, limit.resetsAt!);
    try {
      start(ctx, getSession(ctx, id), { text: "Continue from where you left off." }, `usage-continue:${id}:${current.runId ?? ""}:${limit.resetsAt}`);
    } catch { /* Like the daemon, a refused continuation is not retried for this reset. */ }
  // Backend RECHECK = 60 seconds also bounds native timer durations.
  }, Math.min(60_000, Math.max(0, due - ctx.scheduler.now()))));
}

export function onTurnEvent(ctx: MockContext, listener: (event: TurnEvent) => void): () => void {
  ctx.slice("turnListeners").add(listener);
  return () => { ctx.slice("turnListeners").delete(listener); };
}
function emit(ctx: MockContext, sessionId: string, runId: string, kind: TurnEvent["kind"]) {
  for (const listener of ctx.slice("turnListeners")) listener({ sessionId, runId, kind });
}
/** The app a call acts for: its own `app`, else the connection's (backend D323). */
export function appOf(ctx: MockContext, params: { app?: string | null }): string { return params.app ?? ctx.app; }
export function getSession(ctx: MockContext, id: string): HostSession {
  const session = ctx.slice("sessions").get(id);
  if (!session) ctx.fail("not_found", "session_not_found", `Unknown session ${id}`);
  return structuredClone(session);
}
function blocks(session: HostSession): KnownBlock[] { return (session.session.blocks ?? []).filter(isKnownBlock); }
export function saveSession(ctx: MockContext, session: HostSession, updateTime = true): HostSession {
  session.revision++;
  if (updateTime) session.updatedAt = ctx.scheduler.now();
  publishSession(ctx, session);
  trackUsageResume(ctx, session);
  return session;
}
/** BE decide.rs `brings_back`: a new message unarchives the session it addresses, and only that one. */
function bringBack(session: HostSession) {
  if (!session.archived) return;
  session.archived = false;
  session.archivedAt = undefined;
  session.archivedBy = undefined;
}
function receipt(session: HostSession, commandId: string): CommandReceipt { return { commandId, sessionId: session.session.id, revision: session.revision }; }
// BE d3541ca command.rs:64,69-71 and transcript/session.rs:22 bound titles and messages.
export const PROMPT_CHARS = 256000;
function messageLimits(message: Pick<SessionMessage, "text" | "attachments">) {
  checkLimit("prompt_chars", PROMPT_CHARS, Array.from(message.text).length);
  checkLimit("attachments", 20, message.attachments?.length ?? 0);
}
function attachmentOrigins(ctx: MockContext, files: Attachment[] | null | undefined, kept: readonly Attachment[] = []): Attachment[] | undefined {
  const kind = ctx.clientKind;
  const origin = kind === "desktop" || kind === "web" || kind === "mobile" ? { kind, ...(ctx.deviceId ? { deviceId: ctx.deviceId } : {}) } : undefined;
  return files?.map(file => {
    const stored = kept.find(item => (item.blobId ?? null) === (file.blobId ?? null) && (item.path ?? null) === (file.path ?? null));
    return { ...file, origin: stored ? stored.origin : origin };
  });
}
function promptTitle(message: SessionMessage, harness: string) {
  const seed = message.text.trim().split("\n")[0].trim() || (message.attachments ?? []).map(file => file.name).filter(Boolean).slice(0, 3).join(", ");
  const chars = Array.from(seed);
  return seed ? `${harness} · ${chars.length > 72 ? chars.slice(0, 71).join("") + "…" : seed}` : harness;
}
function running(ctx: MockContext, session: HostSession) {
  if (session.status === "running") ctx.fail("busy", "session_running", "Stop the running turn first");
  const cwd = session.session.worktreeCwd ?? session.session.cwd;
  if (ctx.slice("worktrees").reservations.some(entry => cwd === entry.path || cwd.startsWith(`${entry.path}/`))) ctx.fail("busy", undefined, "This worktree is being removed");
}
function run(ctx: MockContext, sessionId: string, runId: string): Turn {
  const turn = ctx.slice("turns").get(sessionId);
  if (!turn || turn.runId !== runId) ctx.fail("conflict", "stale_run", `Turn ${runId} is not running`);
  return turn;
}
function finish(ctx: MockContext, sessionId: string, state: Extract<TurnState, "settled" | "failed" | "stopped">): HostSession {
  const session = getSession(ctx, sessionId), turn = ctx.slice("turns").get(sessionId)!;
  turn.cancelTimer();
  session.session.blocks = blocks(session).map((block) => {
    if (block.role === "user" && block.id === turn.userId) return { ...block, turn: { ...block.turn, runId: turn.runId, state, endedAt: ctx.scheduler.now(), ...(state === "stopped" ? { stoppedBy: { kind: "user" as const } } : {}), ...(state === "failed" ? { error: "Mock turn failed" } : {}) } };
    if (block.role === "assistant" || block.role === "reasoning") return { ...block, streaming: false };
    if (block.role === "tool" && block.status === "running") return { ...block, status: state === "settled" ? "completed" : "cancelled", approval: block.approval && !block.approval.decided ? { ...block.approval, decided: "cancelled" } : block.approval };
    return block;
  });
  if (state !== "settled") session.session.blocks.push({ id: `${turn.runId}-${state}`, role: "system", text: state === "failed" ? "Mock turn failed" : "Stopped by you.", notice: state === "failed" ? "error" : "interrupt" });
  session.status = "idle"; session.runId = undefined; session.session.busy = false; session.session.pendingQuestion = undefined;
  if (state !== "settled") session.session.queueStatus = "paused";
  ctx.slice("turns").delete(sessionId);
  const cwd = session.session.worktreeCwd ?? session.session.cwd;
  if (![...ctx.slice("sessions").values()].some((other) => other.session.id !== sessionId && other.status === "running" && (other.session.worktreeCwd ?? other.session.cwd) === cwd)) ctx.slice("git").runningCwds.delete(cwd);
  saveSession(ctx, session); emit(ctx, sessionId, turn.runId, state);
  if (state === "settled") startQueued(ctx, sessionId);
  return session;
}
/** Ends session `sessionId`'s running turn, else its background work; whether it ran either. */
function stopWork(ctx: MockContext, sessionId: string): boolean {
  if (ctx.slice("turns").has(sessionId)) { finish(ctx, sessionId, "stopped"); return true; }
  const session = getSession(ctx, sessionId);
  if (!session.session.backgroundTasks?.length) return false;
  delete session.session.backgroundTasks;
  saveSession(ctx, session, false);
  return true;
}
/** The attached sessions below `sessionId`, level by level. */
function attachedBelow(ctx: MockContext, sessionId: string): string[] {
  const sessions = [...ctx.slice("sessions").values()], found: string[] = [];
  for (let level = [sessionId]; level.length;) {
    level = sessions.filter((value) => level.includes(value.session.parentSessionId ?? "")).map((value) => value.session.id)
      .filter((id) => id !== sessionId && !found.includes(id));
    found.push(...level);
  }
  return found;
}
function schedule(ctx: MockContext, sessionId: string, owedMs = 0) {
  const turn = ctx.slice("turns").get(sessionId)!;
  if (turn.script) {
    turn.cancelTimer = ctx.scheduler.setTimeout(() => step(ctx, sessionId), owedMs + (turn.script[turn.phase]?.wait ?? 0));
    return;
  }
  // D17: the daemon saves streaming output every 120 ms.
  turn.cancelTimer = ctx.scheduler.setTimeout(() => step(ctx, sessionId), 120);
}
export function resumeScriptedTurns(ctx: MockContext) {
  for (const [sessionId, turn] of ctx.slice("turns")) if (turn.script && !turn.gate) { turn.cancelTimer(); schedule(ctx, sessionId); }
}
const UNWATCHED_STREAM_MS = 600;
function playScript(ctx: MockContext, sessionId: string, turn: Turn, script: TurnScript) {
  if (turn.phase >= script.length) { finish(ctx, sessionId, "settled"); return; }
  const session = getSession(ctx, sessionId), cwd = session.session.worktreeCwd ?? session.session.cwd;
  const stage = { session, runId: turn.runId, now: ctx.scheduler.now(), choice: turn.choice, write(relative: string, content: string) { session.checkpoint = recordCheckpointEdit(ctx, sessionId, cwd, relative, content); } };
  const aheadMs = ctx.slice("sessionSinks").get(sessionId)?.size ? 0 : UNWATCHED_STREAM_MS;
  let next = script[turn.phase]!, owedMs = 0;
  for (;;) {
    turn.gate = next.play(stage);
    turn.phase++;
    const following = script[turn.phase];
    if (turn.gate || !next.streams || !following?.streams || owedMs + following.wait > aheadMs) break;
    owedMs += following.wait;
    next = following;
  }
  saveSession(ctx, session);
  if (turn.gate) emit(ctx, sessionId, turn.runId, turn.gate === "approval" ? "waiting_approval" : "waiting_answer");
  else schedule(ctx, sessionId, owedMs);
}
function step(ctx: MockContext, sessionId: string) {
  const turn = ctx.slice("turns").get(sessionId);
  if (!turn || turn.gate) return;
  if (turn.script) { playScript(ctx, sessionId, turn, turn.script); return; }
  const session = getSession(ctx, sessionId), list = blocks(session), id = turn.runId;
  switch (turn.phase++) {
    case 0: list.push({ id: `${id}-reason`, role: "reasoning", text: "Inspect the current project before editing.", streaming: true }); break;
    case 1:
      session.session.blocks = list.map((block) => block.role === "reasoning" ? { ...block, streaming: false } : block);
      session.session.blocks.push({ id: `${id}-read`, role: "tool", title: "Read src/main.ts", kind: "read", status: "completed", preview: { kind: "read", path: `${session.session.worktreeCwd ?? session.session.cwd}/src/main.ts`, lines: [{ kind: "context", number: 1, text: "export const app = createApp();" }] } });
      saveSession(ctx, session); schedule(ctx, sessionId); return;
    case 2:
      list.push({ id: `${id}-edit`, role: "tool", title: "Update src/main.ts", kind: "edit", status: "running", approval: { requestId: `${id}/approval` }, preview: { kind: "write", path: `${session.session.worktreeCwd ?? session.session.cwd}/src/main.ts`, lines: [{ kind: "add", text: "export const ready = true;" }], additions: 1 } });
      turn.gate = "approval"; break;
    case 3:
      if (/question/i.test(turn.text)) {
        session.session.pendingQuestion = { requestId: `${id}/question`, title: "Choose the next step", questions: [{ id: "next", prompt: "Which approach?", multiSelect: false, allowCustom: true, options: [{ id: "small", label: "Small change" }, { id: "review", label: "Review first" }] }] };
        turn.gate = "answer";
      } else list.push({ id: `${id}-answer`, role: "assistant", text: "The focused change", streaming: true });
      break;
    case 4:
      if (/fail/i.test(turn.text)) { finish(ctx, sessionId, "failed"); return; }
      const answer = list.find((block) => block.id === `${id}-answer` && block.role === "assistant");
      if (answer && answer.role === "assistant") answer.text = "The focused change is complete.";
      else list.push({ id: `${id}-answer`, role: "assistant", text: "The focused change is complete.", streaming: true });
      break;
    case 5: finish(ctx, sessionId, "settled"); return;
  }
  session.session.blocks = list;
  saveSession(ctx, session);
  if (turn.gate) emit(ctx, sessionId, id, turn.gate === "approval" ? "waiting_approval" : "waiting_answer");
  else schedule(ctx, sessionId);
}
// Backend transcript/handoff.rs HANDOFF_MESSAGE_CHARS and HANDOFF_CHARS (D243).
const HANDOFF_MESSAGE_CHARS = 6_000, HANDOFF_CHARS = 32_000;
const ENDED: ReadonlySet<TurnState> = new Set(["settled", "failed", "stopped", "interrupted"]);
/**
 * The user messages, steers and one reply of each ended turn, as `ended_turn_messages` takes them,
 * with each one's length after the per-message cut.
 */
function endedMessages(list: KnownBlock[]): { user: boolean; chars: number }[] {
  const messages: { user: boolean; chars: number }[] = [];
  let turn: { ended: boolean; users: number[]; reply: number; error: number } | undefined;
  const close = () => {
    if (turn?.ended) messages.push(...turn.users.map(chars => ({ user: true, chars })), { user: false, chars: turn.error + (turn.reply || Array.from("(no reply)").length) });
    turn = undefined;
  };
  for (const block of list) {
    if (block.role === "user" && !block.draft && block.turn) {
      close();
      turn = { ended: ENDED.has(block.turn.state), users: [Array.from(block.text).length], reply: 0, error: block.turn.error ? Array.from(`Error: ${block.turn.error}\n`).length : 0 };
    } else if (block.role === "user" && !block.draft) turn?.users.push(Array.from(block.text).length);
    else if (block.role === "assistant" && turn && block.text.trim()) turn.reply = Array.from(block.text).length;
  }
  close();
  return messages.map(message => ({ ...message, chars: Math.min(message.chars, HANDOFF_MESSAGE_CHARS) }));
}
/** `select`: the newest reply, the newest and the first user message, then whole messages newest first up to the first misfit. */
function handoffCounts(messages: { user: boolean; chars: number }[]): Pick<TurnHandoff, "messages" | "omitted"> {
  const kept = new Set<number>();
  let newestReply = -1, newestUser = -1;
  messages.forEach((message, index) => { if (message.user) newestUser = index; else newestReply = index; });
  for (const index of [newestReply, newestUser, messages.findIndex(message => message.user)]) if (index >= 0) kept.add(index);
  let used = [...kept].reduce((sum, index) => sum + messages[index].chars, 0);
  for (let index = messages.length - 1; index >= 0; index--) {
    if (kept.has(index)) continue;
    if (used + messages[index].chars > HANDOFF_CHARS) break;
    used += messages[index].chars; kept.add(index);
  }
  return { messages: kept.size, omitted: messages.length - kept.size };
}
/**
 * The handoff record a turn on the new harness carries (decide::start_turn): none for a slash
 * command or a compaction, which leave it pending; cleared once a turn takes it, or when nothing
 * ended to hand over. The mock's harness accepts every turn it starts.
 */
function handOver(session: HostSession, text: string): TurnHandoff | undefined {
  const pending = session.session.handoff;
  if (!pending || text.trimStart().startsWith("/")) return undefined;
  session.session.handoff = undefined;
  const messages = endedMessages(blocks(session));
  return messages.length ? { from: pending.from, model: pending.model, ...handoffCounts(messages) } : undefined;
}
/**
 * configure::switch_conversation (D243): switching back to `from` before a turn resumes its
 * conversation; a pending handoff keeps its first `from`; otherwise a session with a sent turn
 * hands its conversation over from that turn's harness and model.
 */
function switchConversation(session: Session, next: string) {
  const pending = session.handoff;
  if (pending?.from === next) {
    session.providerSessionId = pending.conversation ?? undefined; session.providerTranscript = pending.transcript ?? undefined; session.handoff = undefined;
    return;
  }
  if (pending) return;
  const sent = (session.blocks ?? []).filter(isKnownBlock).filter(block => block.role === "user" && !block.draft && !!block.turn);
  const latest = sent[sent.length - 1];
  if (!latest || latest.role !== "user") return;
  session.handoff = { from: latest.turnModel?.harness ?? session.harness, model: latest.turnModel?.id ?? session.model, conversation: session.providerSessionId, transcript: session.providerTranscript };
  session.providerSessionId = undefined; session.providerTranscript = undefined;
}
/** The running turn started on a harness the session has since switched from, so nothing joins it (D243). */
function switchedTurn(session: HostSession): boolean {
  const user = blocks(session).find(block => block.role === "user" && block.turn?.runId === session.runId);
  return session.status === "running" && user?.role === "user" && !!user.turnModel && user.turnModel.harness !== session.session.harness;
}
function start(ctx: MockContext, session: HostSession, message: SessionMessage, commandId: string, compaction?: Compaction): HostSession {
  messageLimits(message);
  running(ctx, session);
  const list = blocks(session);
  if (list.some((block) => block.id === commandId)) ctx.fail("conflict", "block_id_in_use", `Block ${commandId} already exists`);
  if (!message.text.trim() && !message.attachments?.length && !message.presentation?.noteCard) ctx.fail("bad_request", "empty_message", "A message needs text, an attachment or a note");
  bindSessionBlobs(ctx, (message.attachments ?? []).map(file => file.blobId), session.session.id);
  const product = { claude: "Claude Code", codex: "Codex", opencode: "OpenCode", pi: "Pi" }[session.session.harness];
  if (!list.some(block => block.role === "user" && !block.draft) && (session.session.title === session.session.harness || session.session.title === product))
    session.session.title = promptTitle(message, session.session.harness);
  const runId = crypto.randomUUID();
  session.session.blocks = list.filter((block) => block.role !== "user" || !block.draft);
  const { harness, model } = session.session;
  const turnModel = { harness, id: model, name: ctx.slice("models").models[harness]?.find(item => item.id === model)?.name ?? model };
  const handoff = handOver(session, message.text);
  session.session.blocks.push({ id: commandId, role: "user", actor: { kind: "user" }, text: message.text, attachments: message.attachments, noteCard: message.presentation?.noteCard, turn: { runId, state: "running", startedAt: ctx.scheduler.now(), lastUserInputAt: ctx.scheduler.now(), provenance: { initiatedBy: { kind: "user" }, exchangeId: commandId } }, startedAt: ctx.scheduler.now(), acceptedAt: ctx.scheduler.now(), turnModel, ...(handoff ? { handoff } : {}), ...(compaction ? { compaction } : {}) });
  ctx.slice("agents").changes.delete(session.session.id);
  ctx.slice("agents").baselines.delete(session.session.id);
  session.status = "running"; session.runId = runId; session.session.busy = true; session.session.pendingQuestion = undefined;
  session.session.usageLimit = undefined;
  ctx.slice("git").runningCwds.add(session.session.worktreeCwd ?? session.session.cwd);
  ctx.slice("turns").set(session.session.id, { runId, userId: commandId, text: message.text, phase: 0, script: ctx.world.script?.(session, message.text), cancelTimer() {} });
  saveSession(ctx, session); schedule(ctx, session.session.id); return session;
}
/**
 * A fixture session saved mid-turn gets its live turn, so its approval, question and stop work
 * as a running session's do. `step` resumes after the gate: approvals open in phase 2, questions
 * in phase 3; a turn with no gate waits where it is until it is stopped.
 */
export function adoptFixtureTurn(ctx: MockContext, session: HostSession) {
  if (session.status !== "running" || !session.runId || ctx.slice("turns").has(session.session.id)) return;
  const user = blocks(session).find((block) => block.role === "user" && block.turn?.runId === session.runId);
  if (!user || user.role !== "user") return;
  const approval = blocks(session).some((block) => block.role === "tool" && !!block.approval && !block.approval.decided);
  const gate = session.session.pendingQuestion ? "answer" as const : approval ? "approval" as const : undefined;
  ctx.slice("turns").set(session.session.id, { runId: session.runId, userId: user.id, text: user.text, phase: gate === "answer" ? 4 : gate === "approval" ? 3 : 2, gate, cancelTimer() {} });
}
function chosen(pending: PendingQuestion, reply: Extract<QuestionReply, { answers: unknown }>): string | undefined {
  const [question] = pending.questions;
  if (!question) return undefined;
  return reply.custom?.[question.id]?.trim() || question.options.find(option => option.id === reply.answers[question.id]?.[0])?.label;
}
export function queueAgentMessage(ctx: MockContext, message: AgentMessage, commandId: string) {
  const session = getSession(ctx, message.to);
  session.session.queuedMessages = [...session.session.queuedMessages ?? [], { id: commandId, text: envelope([message]), followUp: "queue", agentMessages: [message] }];
  saveSession(ctx, session); startQueued(ctx, message.to);
}
function startQueued(ctx: MockContext, sessionId: string) {
  const session = getSession(ctx, sessionId), head = session.session.queuedMessages?.[0];
  if (session.status === "running" || !head || session.session.queueStatus === "paused" || head.id === session.session.editingQueuedMessageId) return;
  session.session.queuedMessages!.shift();
  start(ctx, session, { text: head.text, attachments: head.attachments, presentation: { noteCard: head.noteCard } }, head.id);
  const first = head.agentMessages?.[0];
  if (!first) return;
  session.session.blocks = blocks(session).map(block => block.role === "user" && block.id === head.id ? { ...block, actor: first.origin ?? { kind: "agent", sessionId: first.from }, agentMessages: head.agentMessages } : block);
  saveSession(ctx, session);
}
/**
 * BE automations launcher.rs `launch_targeted`: one queue command with `followUp: steer` and a
 * message stamped with the automation, `from` the target itself. A running session takes it in at
 * once, as the harness's acceptance does; otherwise it waits in the queue or starts a turn.
 * Returns whether it was taken in without a turn of its own.
 */
export function queueAutomationMessage(ctx: MockContext, sessionId: string, automation: AutomationSender, prompt: string, commandId: string): boolean {
  const session = getSession(ctx, sessionId);
  bringBack(session);
  const origin: Actor = { kind: "automation", automationId: automation.id };
  const message: AgentMessage = { version: 1, kind: "message", from: sessionId, to: sessionId, origin, automation, body: prompt };
  const text = `<minicode kind="automation" name="${automation.name}" id="${automation.id}">\n${prompt}\n</minicode>`;
  if (session.status === "running") {
    session.session.blocks = [...blocks(session), { id: commandId, role: "user", actor: origin, acceptedAt: ctx.scheduler.now(), text, agentMessages: [message] }];
    saveSession(ctx, session);
    return true;
  }
  session.session.queuedMessages = [...session.session.queuedMessages ?? [], { id: commandId, text, followUp: "steer", agentMessages: [message] }];
  saveSession(ctx, session); startQueued(ctx, sessionId);
  return false;
}
function queued(ctx: MockContext, session: HostSession, queueId: string) {
  const message = session.session.queuedMessages?.find((item) => item.id === queueId);
  if (!message) ctx.fail("not_found", "queued_message_not_found", `Unknown queued message ${queueId}`);
  return message;
}
/** Backend `queue::own` (D272): another session's queued message goes as it came, in its own turn. */
/**
 * BE `core/queue.rs` `unchanged` (D275): an edit's save or removal goes through only while the
 * message still has the text and the files, by blob and path in order, the edit started from;
 * otherwise it is refused with the message as it is now.
 */
function unchanged(message: QueuedMessage, expected: { text: string; attachments?: Attachment[] | null } | null | undefined) {
  if (!expected) return;
  const source = (file: Attachment) => `${file.blobId ?? ""}\0${file.path ?? ""}`;
  const now = (message.attachments ?? []).map(source), then = (expected.attachments ?? []).map(source);
  if (message.text === expected.text && now.length === then.length && now.every((key, index) => key === then[index])) return;
  const text = "the queued message changed since the edit began";
  throw new HostError(text, { wire: { code: "conflict", reason: "queued_message_changed", message: text, retryable: false, uncertain: false, current: JSON.parse(JSON.stringify(message)) } });
}

/** BE `editLastTurn`'s checks: the index of the last turn, which an edit replaces. */
function editable(ctx: MockContext, session: HostSession): number {
  running(ctx, session);
  const list = blocks(session), last = [...list].reverse().find((block) => block.role === "user" && !!block.turn), index = last ? list.indexOf(last) : -1;
  if (index < 0 || session.session.pendingQuestion || session.session.queuedMessages?.length) ctx.fail("unsupported", "nothing_to_edit", "There is no editable last turn");
  // BE sessions/src/errors.rs `WakeNotEditable`.
  if (last?.role === "user" && last.wake) ctx.fail("conflict", "wake_not_editable", "the last turn was started by the agent, not sent; it can't be edited");
  return index;
}

function own(ctx: MockContext, message: QueuedMessage) {
  if (message.agentMessages?.length) ctx.fail("unsupported", "agent_message", "another session's queued message is sent as it came, in its own turn");
  return message;
}
function harness(ctx: MockContext, id: string) {
  if (!ctx.slice("models").models[id]) ctx.fail("unavailable", "harness_unavailable", `Harness ${id} is unavailable`);
}

// BE command.rs UNDO_MS (D276): four times the clients' 2500 ms Undo window.
const UNDO_MS = 10_000;
type Held = SessionMessage & { sessionId: string; draftBlockId?: string | null; followUp?: SendingMessage["followUp"] };
/**
 * BE core/sending.rs (D276): the message is checked as it would go now, waits as
 * `Session.sending` with its follow-up choice resolved from `sessions.followUpBehavior`, and goes,
 * under the same command id, as the command its method names once its window ends; a refusal
 * stays on it. A create's first message is held `created`: its Undo deletes the session.
 */
function hold(ctx: MockContext, session: HostSession, method: SendingMethod, params: Held, commandId: string, created = false): HostSession {
  const ms = params.undoMs!;
  if (ms < 1) ctx.fail("bad_request", "invalid_params", "undoMs must be at least 1");
  checkLimit("undo_ms", UNDO_MS, ms);
  messageLimits(params);
  if (method === "send" && !params.draftBlockId) {
    running(ctx, session);
    if (!params.text.trim() && !params.attachments?.length && !params.presentation?.noteCard) ctx.fail("bad_request", "empty_message", "A message needs text, an attachment or a note");
  }
  if (method === "editLastTurn") editable(ctx, session);
  bindSessionBlobs(ctx, (params.attachments ?? []).map(file => file.blobId), session.session.id);
  const until = ctx.scheduler.now() + ms;
  const setting = ctx.slice("settings").settings["sessions.followUpBehavior"] === "queue" ? "queue" : "steer";
  const followUp = method === "editLastTurn" ? undefined : method === "steer" ? "steer" : params.followUp ?? setting;
  session.session.sending = [...session.session.sending ?? [], { id: commandId, method, text: params.text, attachments: params.attachments, presentation: params.presentation, followUp, draftBlockId: params.draftBlockId, until, ...(created ? { created } : {}) }];
  ctx.scheduler.setTimeout(() => sendHeld(ctx, session.session.id, commandId), ms);
  return saveSession(ctx, session);
}
/** BE `sending::due_command`: an edit stays an edit, a draft's send a send; else a turn when none runs, otherwise a steer or a queued message by its follow-up choice. */
function sendHeld(ctx: MockContext, sessionId: string, id: string) {
  const current = ctx.slice("sessions").get(sessionId), held = current?.session.sending?.find(item => item.id === id);
  if (!current || !held || held.refused) return;
  const session = getSession(ctx, sessionId);
  session.session.sending = session.session.sending!.filter(item => item.id !== id);
  ctx.slice("sessions").set(sessionId, session);
  const params = { sessionId, text: held.text, attachments: held.attachments, presentation: held.presentation, followUp: held.followUp, draftBlockId: held.draftBlockId };
  const method = held.method === "editLastTurn" ? "sessions.editLastTurn"
    : session.status !== "running" || held.draftBlockId ? "sessions.send"
      : held.followUp === "queue" ? "sessions.queue" : "sessions.steer";
  try {
    turnMethods[method](ctx, params, { commandId: id });
  } catch (error) {
    const refused = getSession(ctx, sessionId), wire = error instanceof HostError ? error.wire : undefined;
    refused.session.sending = [...refused.session.sending ?? [], { ...held, refused: wire ?? { code: "internal", message: String(error), retryable: false, uncertain: false } }];
    saveSession(ctx, refused, false);
  }
}

export const turnMethods = {
  "sessions.create": (ctx, params, { commandId }) => {
    const project = ctx.slice("projects").find((item) => item.id === params.projectId);
    if (!project) return ctx.fail("not_found", "project_not_found", `Unknown project ${params.projectId}`);
    if (params.presentation?.title != null) checkLimit("session_title_chars", 200, Array.from(params.presentation.title).length);
    harness(ctx, params.harness);
    if (params.worktreeCwd && params.worktreeCwd !== project.cwd && ctx.slice("worktrees").trees.get(params.worktreeCwd)?.projectId !== project.id) ctx.fail("bad_request", "worktree_unavailable", `Worktree ${params.worktreeCwd} is unavailable`);
    if (params.agentMode !== undefined && params.agentMode !== "operator" && params.agentMode !== "orchestrate" && params.agentMode !== "off") ctx.fail("bad_request", "invalid_params", `Unknown agent mode ${params.agentMode}`);
    const id = crypto.randomUUID(), now = ctx.scheduler.now();
    const texts = objectiveTexts(ctx, params.objectives ?? []);
    if (texts.length && params.presentation?.inboxAsk) ctx.fail("bad_request", "ask_session", "Ask sessions cannot have objectives");
    // BE sessions/src/decide.rs admit_create: the mode a create names is the session's before its first turn starts.
    const app = appOf(ctx, params);
    const session: HostSession = { app, projectId: project.id, revision: 0, ...(params.attributes && Object.keys(params.attributes).length ? { attributes: { [`app:${app}`]: { ...params.attributes } } } : {}), createdAt: now, updatedAt: now, status: "idle", autoWorktreeBranch: params.autoWorktreeBranch, ...(params.agentMode ? { agentMode: params.agentMode } : {}),
      ...(texts.length ? { objectives: texts.map((text, index) => ({ id: `obj-${commandId}-${index}`, text, createdAt: now, updatedAt: now })) } : {}),
      session: { id, cwd: project.cwd, worktreeCwd: params.worktreeCwd && params.worktreeCwd !== project.cwd ? params.worktreeCwd : undefined, harness: params.harness, model: params.model, modelSettings: params.modelSettings ?? {}, runtimeMode: params.runtimeMode, title: params.presentation?.title || params.harness, inboxAsk: params.presentation?.inboxAsk, linkedWorkItem: params.presentation?.linkedWorkItem, blocks: [] } };
    if (params.initialMessage) params = { ...params, initialMessage: { ...params.initialMessage, attachments: attachmentOrigins(ctx, params.initialMessage.attachments) } };
    if (params.initialMessage?.undoMs != null) return receipt(hold(ctx, session, "send", { ...params.initialMessage, sessionId: id }, commandId!, true), commandId!);
    return receipt(params.initialMessage ? start(ctx, session, params.initialMessage, commandId!) : saveSession(ctx, session), commandId!);
  },
  "sessions.history": (ctx, { sessionId, before, limit, view }) => {
    const session = getSession(ctx, sessionId);
    if (limit === 0) ctx.fail("bad_request", "invalid_params", "a history page holds at least one block; limit is 0");
    checkLimit("session_history_blocks", 1000, limit);
    const blocks = session.session.blocks ?? [];
    const anchor = blocks.findIndex((block) => block.id === before);
    if (anchor < 0) ctx.fail("not_found", "history_anchor_gone", `Block ${before} is no longer in the session`);
    const start = Math.max(0, anchor - limit), page = blocks.slice(start, anchor);
    const shown = view === "chat" ? chatForm({ ...session, session: { ...session.session, blocks: page } }).session.blocks ?? [] : page;
    return { blocks: structuredClone(shown), before: start > 0 && page.length ? page[0]!.id : null };
  },
  // BE sessions decide.rs `admit_reset` (D336): idle sessions only; the transcript keeps every block.
  "sessions.reset": (ctx, { sessionId }, { commandId }) => {
    const session = getSession(ctx, sessionId);
    const busy = session.status === "running" || ctx.slice("turns").has(sessionId) ? "a running turn"
      : session.session.queuedMessages?.length ? "queued messages"
      : session.session.sending?.length ? "a send in its undo window"
      : session.session.backgroundTasks?.length ? "background work" : undefined;
    if (busy) ctx.fail("busy", "session_busy", `The session is busy with ${busy}; reset it once it is idle`);
    session.session.blocks = [...session.session.blocks ?? [], { id: crypto.randomUUID(), role: "system", notice: "reset",
      text: "The conversation was reset. Later turns start a new conversation without what came before." }];
    session.session.providerSessionId = undefined;
    session.session.handoff = undefined;
    return receipt(saveSession(ctx, session), commandId!);
  },
  "sessions.fork": (ctx, { sessionId, app }, { commandId }) => {
    const owner = appOf(ctx, { app });
    const source = getSession(ctx, sessionId);
    if ((source.app ?? "minicode") !== owner) ctx.fail("not_found", "session_not_found", `Unknown session ${sessionId}`);
    if (owner !== "minicode") ctx.fail("unsupported", "fork_unsupported", "Forking chats is not supported in this app");
    if (source.session.inboxAsk) ctx.fail("bad_request", "ask_session", "Ask sessions cannot be forked");
    const known = blocks(source);
    const needsInput = !!source.session.pendingQuestion
      || (source.session.nativeAgents ?? []).some((agent) => (agent.interactions?.length ?? 0) > 0)
      || known.some((block) => (block.role === "approval" && !block.decided) || (block.role === "tool" && !!block.approval && !block.approval.decided));
    if (source.status === "running" || source.session.busy || ctx.slice("turns").has(sessionId)) {
      ctx.fail("busy", "session_running", "Wait for the current turn to finish before forking this chat");
    }
    if (needsInput) {
      ctx.fail("busy", "session_needs_input", "Respond to the pending approval or question before forking this chat");
    }
    if (source.session.sending?.some((message) => !message.refused)) {
      ctx.fail("busy", "session_sending", "Wait for the message in its Undo window to send before forking this chat");
    }
    if (!known.some((block) => block.role === "user" && !block.draft)) {
      ctx.fail("bad_request", "session_empty", "Send a message before forking this chat");
    }
    const id = crypto.randomUUID(), now = ctx.scheduler.now();
    const copiedBlocks = (source.session.blocks ?? [])
      .filter((block) => !(isKnownBlock(block) && block.role === "user" && block.draft))
      .map((block) => {
        if (!isKnownBlock(block)) return structuredClone(block);
        if (block.role === "tool") return { ...structuredClone(block), background: false, streaming: false };
        if (block.role === "assistant" || block.role === "reasoning") return { ...structuredClone(block), streaming: false };
        if (block.role === "tasks") {
          const next = structuredClone(block);
          delete next.providerSessionId;
          return next;
        }
        return structuredClone(block);
      });
    const blobIds = new Set<string>();
    for (const block of copiedBlocks) {
      if (!isKnownBlock(block)) continue;
      if (block.role === "user") for (const file of block.attachments ?? []) if (file.blobId) blobIds.add(file.blobId);
      if (block.role === "image" && block.image?.blobId) blobIds.add(block.image.blobId);
    }
    if (blobIds.size) bindSessionBlobs(ctx, [...blobIds], id);
    const suffix = " (fork)";
    const base = Array.from(source.session.title).slice(0, 200 - Array.from(suffix).length).join("");
    const title = `${base}${suffix}`;
    const lastTurnModel = [...known].reverse().find((block): block is Extract<KnownBlock, { role: "user" }> => block.role === "user" && !block.draft && !!block.turnModel)?.turnModel;
    const fork: HostSession = {
      app: source.app,
      projectId: source.projectId,
      revision: 0,
      status: "idle",
      ...(source.agentMode ? { agentMode: source.agentMode } : {}),
      ...(source.objectives?.length ? { objectives: structuredClone(source.objectives) } : {}),
      createdAt: now,
      updatedAt: now,
      seenAt: now,
      session: {
        id,
        harness: source.session.harness,
        model: source.session.model,
        modelSettings: structuredClone(source.session.modelSettings ?? {}),
        runtimeMode: source.session.runtimeMode,
        title,
        cwd: source.session.cwd,
        ...(source.session.branch ? { branch: source.session.branch } : {}),
        ...(source.session.worktreeCwd ? { worktreeCwd: source.session.worktreeCwd } : {}),
        ...(source.session.worktreeRemoved ? { worktreeRemoved: true } : {}),
        ...(source.session.fallbackDisabled ? { fallbackDisabled: true } : {}),
        ...(source.session.fallbackModels?.length ? { fallbackModels: structuredClone(source.session.fallbackModels) } : {}),
        ...(lastTurnModel ? { handoff: { from: lastTurnModel.harness, model: lastTurnModel.id, reason: "fresh" } } : {}),
        blocks: copiedBlocks,
      },
    };
    return receipt(saveSession(ctx, fork), commandId!);
  },
  "sessions.configure": (ctx, params, { commandId }) => {
    const session = getSession(ctx, params.sessionId);
    const nextHarness = params.harness ?? session.session.harness; harness(ctx, nextHarness);
    const tasks = session.session.backgroundTasks?.length ?? 0;
    // Backend W21: a harness switch would end the background work the session's process runs.
    if (nextHarness !== session.session.harness && tasks) ctx.fail("busy", "background_work_running", `${tasks === 1 ? "1 background task is" : `${tasks} background tasks are`} running; this change restarts the agent. Stop them or wait.`);
    // The running turn keeps its harness and settings; the session shows the new ones (D243).
    const changes: SettingChange2[] = [];
    const before = ctx.slice("agents").baselines.get(params.sessionId) ?? {
      harness: session.session.harness, model: session.session.model,
      modelSettings: structuredClone(session.session.modelSettings ?? {}), runtimeMode: session.session.runtimeMode,
    };
    for (const [kind, from, to] of [["harness", before.harness, nextHarness], ["model", before.model, params.model], ["runtimeMode", before.runtimeMode, params.runtimeMode]] as const)
      if (from !== to) changes.push({ kind, from, to });
    for (const key of new Set([...Object.keys(before.modelSettings ?? {}), ...Object.keys(params.modelSettings ?? {})])) {
      const from = before.modelSettings?.[key], to = params.modelSettings?.[key];
      if (from !== to) changes.push({ kind: "modelSetting", key, from, to });
    }
    if (changes.length) {
      ctx.slice("agents").baselines.set(params.sessionId, before);
      ctx.slice("agents").changes.set(params.sessionId, { at: ctx.scheduler.now(), changes });
    } else {
      ctx.slice("agents").changes.delete(params.sessionId);
      ctx.slice("agents").baselines.delete(params.sessionId);
    }
    if (nextHarness !== session.session.harness) switchConversation(session.session, nextHarness);
    session.session = { ...session.session, harness: nextHarness, model: params.model, modelSettings: params.modelSettings ?? {}, runtimeMode: params.runtimeMode };
    return receipt(saveSession(ctx, session), commandId!);
  },
  "sessions.selectWorktree": (ctx, params, { commandId }) => {
    let session = getSession(ctx, params.sessionId);
    const project = ctx.slice("projects").find((item) => item.id === session.projectId)!;
    if (!!params.worktreePath === !!params.mode) return ctx.fail("bad_request", "select_worktree_invalid", "Choose exactly one worktree path or mode");
    if (session.status === "running" || session.session.queuedMessages?.length) return ctx.fail("busy", "session_busy", "Stop the turn and clear the queue before selecting a worktree");
    const started = blocks(session).some((block) => block.role === "user" && !block.draft);
    if (params.mode) {
      if (started) return ctx.fail("bad_request", "workspace_mode_fixed", "A started conversation keeps its workspace");
      session.session.workspaceMode = params.mode; session.session.worktreeBase = params.base;
      session.session.worktreeCwd = undefined; session.autoWorktreeBranch = undefined;
    } else {
      const path = params.worktreePath!;
      if (path !== project.cwd && ctx.slice("worktrees").trees.get(path)?.projectId !== project.id) return ctx.fail("bad_request", "worktree_unavailable", `Worktree ${path} is unavailable`);
      if (started && !session.session.worktreeRemoved && path !== (session.session.worktreeCwd ?? session.session.cwd)) session = { ...session, revision: 0, createdAt: ctx.scheduler.now(), session: { ...session.session, id: crypto.randomUUID(), blocks: [], providerSessionId: undefined } };
      session.session.worktreeCwd = path === project.cwd ? undefined : path; session.session.worktreeRemoved = false; session.autoWorktreeBranch = params.autoWorktreeBranch;
      session.session.workspaceMode = undefined; session.session.worktreeBase = undefined;
    }
    return receipt(saveSession(ctx, session), commandId!);
  },
  "sessions.send": (ctx, params, { commandId }) => {
    messageLimits(params);
    const session = getSession(ctx, params.sessionId);
    params = { ...params, attachments: attachmentOrigins(ctx, params.attachments) };
    if (params.undoMs != null) return receipt(hold(ctx, session, "send", params, commandId!), commandId!);
    bringBack(session);
    let message: SessionMessage = params;
    if (params.draftBlockId) {
      const draft = blocks(session).find((block) => block.id === params.draftBlockId && block.role === "user" && block.draft);
      if (!draft || draft.role !== "user") return ctx.fail("not_found", "draft_not_found", `Unknown draft ${params.draftBlockId}`);
      message = { ...params, text: params.text || draft.text, attachments: draft.attachments?.length ? draft.attachments : params.attachments };
    }
    return receipt(start(ctx, session, message, commandId!), commandId!);
  },
  // Backend W24: without a run id, Stop ends the running turn, else the idle session's background
  // work. Backend D283: with `agents`, it does the same for every attached session below.
  "sessions.cancel": (ctx, { sessionId, runId, agents }, { commandId }) => {
    if (runId != null) run(ctx, sessionId, runId);
    const members = agents ? [sessionId, ...attachedBelow(ctx, sessionId)] : [sessionId];
    const stopped = members.filter((id) => stopWork(ctx, id));
    if (!stopped.length) return ctx.fail("conflict", "stale_run", "this request belongs to a finished or replaced turn");
    return receipt(getSession(ctx, sessionId), commandId!);
  },
  "sessions.approve": (ctx, { sessionId, runId, requestId, decision }, { commandId }) => {
    const turn = run(ctx, sessionId, runId), session = getSession(ctx, sessionId);
    const tool = blocks(session).find((block) => block.role === "tool" && block.approval?.requestId === requestId);
    if (turn.gate !== "approval" || !tool || tool.role !== "tool" || tool.approval?.decided) return ctx.fail("conflict", "already_resolved", `Approval ${requestId} is not open`);
    session.session.blocks = blocks(session).map((block) => block.id === tool.id ? { ...tool, status: decision !== "allow" ? "cancelled" : turn.script ? "running" : "completed", approval: { requestId, decided: decision } } : block);
    if (decision === "allow" && !turn.script) {
      const cwd = session.session.worktreeCwd ?? session.session.cwd;
      const node = ctx.slice("files").environments[ctx.env ?? "local"][`${cwd}/src/main.ts`];
      session.checkpoint = recordCheckpointEdit(ctx, sessionId, cwd, "src/main.ts", (node?.kind === "text" ? node.content : "") + "export const ready = true;\n");
    }
    turn.gate = undefined; saveSession(ctx, session); schedule(ctx, sessionId); return receipt(session, commandId!);
  },
  "sessions.answer": (ctx, { sessionId, runId, requestId, reply }, { commandId }) => {
    const turn = run(ctx, sessionId, runId), session = getSession(ctx, sessionId);
    if (turn.gate !== "answer" || session.session.pendingQuestion?.requestId !== requestId) ctx.fail("conflict", "already_resolved", `Question ${requestId} is not open`);
    turn.choice = reply.kind === "answered" ? chosen(session.session.pendingQuestion!, reply) : undefined;
    session.session.pendingQuestion = undefined; turn.gate = undefined; saveSession(ctx, session); schedule(ctx, sessionId); return receipt(session, commandId!);
  },
  "sessions.keepQuestionOpen": (ctx, { sessionId, runId, requestId }, { commandId }) => {
    run(ctx, sessionId, runId); const session = getSession(ctx, sessionId), question = session.session.pendingQuestion;
    if (!question || question.requestId !== requestId) return ctx.fail("conflict", "already_resolved", `Question ${requestId} is not open`);
    if (!question.autoResolveAt) ctx.fail("unsupported", "no_timed_question", "The question has no deadline");
    question.autoResolveAt = undefined; return receipt(saveSession(ctx, session), commandId!);
  },
  "sessions.draft": (ctx, { sessionId, text, attachments }, { commandId }) => {
    messageLimits({ text, attachments });
    const session = getSession(ctx, sessionId); running(ctx, session);
    attachments = attachmentOrigins(ctx, attachments);
    if (blocks(session).some((block) => block.role === "user" && block.draft)) ctx.fail("conflict", "draft_exists", "A draft already exists");
    bindSessionBlobs(ctx, (attachments ?? []).map(file => file.blobId), sessionId);
    session.session.blocks = [...blocks(session), { id: commandId!, role: "user", text, attachments, draft: true }];
    return receipt(saveSession(ctx, session), commandId!);
  },
  "sessions.removeDraft": (ctx, { sessionId, draftBlockId }, { commandId }) => {
    const session = getSession(ctx, sessionId);
    if (!blocks(session).some((block) => block.role === "user" && block.draft && block.id === draftBlockId)) ctx.fail("not_found", "draft_not_found", `Unknown draft ${draftBlockId}`);
    session.session.blocks = blocks(session).filter((block) => block.id !== draftBlockId); return receipt(saveSession(ctx, session), commandId!);
  },
  "sessions.compact": (ctx, { sessionId }, { commandId }) => receipt(start(ctx, getSession(ctx, sessionId), { text: "/compact" }, commandId!, { origin: "user" }), commandId!),
  "sessions.editLastTurn": (ctx, params, { commandId }) => {
    messageLimits(params);
    const session = getSession(ctx, params.sessionId);
    const index = editable(ctx, session), last = blocks(session)[index];
    params = { ...params, attachments: attachmentOrigins(ctx, params.attachments, last.role === "user" ? last.attachments ?? [] : []) };
    if (params.undoMs != null) return receipt(hold(ctx, session, "editLastTurn", params, commandId!), commandId!);
    bringBack(session);
    session.session.blocks = blocks(session).slice(0, index); return receipt(start(ctx, session, params, commandId!), commandId!);
  },
  "sessions.queue": (ctx, params, { commandId }) => {
    messageLimits(params);
    const session = getSession(ctx, params.sessionId);
    params = { ...params, attachments: attachmentOrigins(ctx, params.attachments) };
    if (params.undoMs != null) return receipt(hold(ctx, session, "queue", params, commandId!), commandId!);
    bringBack(session);
    bindSessionBlobs(ctx, (params.attachments ?? []).map(file => file.blobId), params.sessionId);
    session.session.queuedMessages = [...session.session.queuedMessages ?? [], { id: commandId!, text: params.text, attachments: params.attachments, noteCard: params.presentation?.noteCard, ...(params.followUp ? { followUp: params.followUp } : {}) }];
    saveSession(ctx, session); startQueued(ctx, params.sessionId); return receipt(getSession(ctx, params.sessionId), commandId!);
  },
  "sessions.queue.move": (ctx, { sessionId, queueId, beforeQueueId }, { commandId }) => {
    const session = getSession(ctx, sessionId);
    if (session.session.sending?.some(message => message.id === queueId)) ctx.fail("conflict", "queue_sending", `queued message ${queueId} is sending`);
    const message = queued(ctx, session, queueId);
    if (beforeQueueId != null) queued(ctx, session, beforeQueueId);
    if (queueId === beforeQueueId) return receipt(session, commandId!);
    const original = session.session.queuedMessages!;
    const from = original.findIndex(item => item.id === queueId);
    const messages = original.filter(item => item.id !== queueId);
    const to = beforeQueueId == null ? messages.length : messages.findIndex(item => item.id === beforeQueueId);
    if (from === to) return receipt(session, commandId!);
    const held = original.findIndex(item => item.id === session.session.editingQueuedMessageId);
    if (held >= Math.min(from, to) && held <= Math.max(from, to)) ctx.fail("forbidden", "queue_held", "A message is held for editing");
    messages.splice(to, 0, message);
    session.session.queuedMessages = messages;
    return receipt(saveSession(ctx, session), commandId!);
  },
  "sessions.queue.update": (ctx, params, { commandId }) => {
    const { sessionId, queueId, text } = params;
    const session = getSession(ctx, sessionId), message = own(ctx, queued(ctx, session, queueId));
    unchanged(message, params.expected);
    // Backend D273: a sent list replaces the message's files, an omitted one keeps them.
    const attachments = attachmentOrigins(ctx, params.attachments, message.attachments ?? []) ?? message.attachments;
    messageLimits({ text, attachments });
    if (!text.trim() && !attachments?.length) ctx.fail("bad_request", "empty_message", "A queued message needs content");
    bindSessionBlobs(ctx, (params.attachments ?? []).map(file => file.blobId), sessionId);
    message.text = text; message.attachments = attachments;
    return receipt(saveSession(ctx, session), commandId!);
  },
  // As the backend's `queue::remove` (D272, D298): the user discards another session's message
  // whose delivery is uncertain, or any while the queue is paused.
  "sessions.queue.remove": (ctx, { sessionId, queueId, expected }, { commandId }) => { const session = getSession(ctx, sessionId), message = queued(ctx, session, queueId); unchanged(session.session.queueStatus === "paused" || session.session.uncertainQueueIds?.includes(queueId) ? message : own(ctx, message), expected); session.session.queuedMessages = session.session.queuedMessages!.filter((item) => item.id !== queueId); if (session.session.editingQueuedMessageId === queueId) session.session.editingQueuedMessageId = undefined; saveSession(ctx, session); if (message.agentMessages?.length) emit(ctx, sessionId, queueId, "discarded"); startQueued(ctx, sessionId); return receipt(session, commandId!); },
  "sessions.queue.hold": (ctx, { sessionId, queueId }, { commandId }) => { const session = getSession(ctx, sessionId); own(ctx, queued(ctx, session, queueId)); session.session.editingQueuedMessageId = queueId; return receipt(saveSession(ctx, session), commandId!); },
  // As the backend's `queue::release`: no queued row needed, only a hold on another message refuses.
  "sessions.queue.release": (ctx, { sessionId, queueId }, { commandId }) => { const session = getSession(ctx, sessionId); const held = session.session.editingQueuedMessageId; if (held && held !== queueId) ctx.fail("bad_request", "hold_mismatch", "Another message is held"); session.session.editingQueuedMessageId = undefined; saveSession(ctx, session); startQueued(ctx, sessionId); return receipt(session, commandId!); },
  "sessions.queue.resume": (ctx, { sessionId }, { commandId }) => {
    const session = getSession(ctx, sessionId);
    if (session.status === "running" || session.session.queueStatus !== "paused" || !session.session.queuedMessages?.length) ctx.fail("busy", "queue_not_paused", "There is no paused queue to resume");
    const edit = session.session.queuePause === "edit";
    session.session.queueStatus = undefined; session.session.queuePause = undefined;
    if (edit) { saveSession(ctx, session); startQueued(ctx, sessionId); return receipt(getSession(ctx, sessionId), commandId!); }
    return receipt(start(ctx, session, { text: "Continue" }, commandId!), commandId!);
  },
  "sessions.steer": (ctx, params, call): CommandReceipt => {
    const { commandId } = call;
    messageLimits(params);
    const session = getSession(ctx, params.sessionId);
    if (session.status !== "running") return turnMethods["sessions.send"](ctx, { ...params, followUp: "steer" }, call);
    params = { ...params, attachments: attachmentOrigins(ctx, params.attachments) };
    if (params.undoMs != null) return receipt(hold(ctx, session, "steer", params, commandId!), commandId!);
    bringBack(session);
    bindSessionBlobs(ctx, (params.attachments ?? []).map(file => file.blobId), params.sessionId);
    // A steer during a switched turn waits first in the queue for the new harness (D243).
    if (switchedTurn(session)) session.session.queuedMessages = [{ id: commandId!, text: params.text, attachments: params.attachments, noteCard: params.presentation?.noteCard }, ...session.session.queuedMessages ?? []];
    else {
      session.session.blocks = blocks(session).map(block => block.role === "user" && block.turn?.runId === session.runId ? { ...block, turn: { ...block.turn, lastUserInputAt: ctx.scheduler.now() } } : block);
      session.session.blocks.push({ id: commandId!, role: "user", actor: { kind: "user" }, acceptedAt: ctx.scheduler.now(), text: params.text, attachments: params.attachments, noteCard: params.presentation?.noteCard });
    }
    return receipt(saveSession(ctx, session), commandId!);
  },
  "sessions.queue.steer": (ctx, { sessionId, queueId }, call) => {
    const session = getSession(ctx, sessionId), message = own(ctx, queued(ctx, session, queueId));
    if (session.status !== "running") ctx.fail("conflict", "not_running", "There is no running turn to steer");
    session.session.queuedMessages = session.session.queuedMessages!.filter((item) => item.id !== queueId); session.session.editingQueuedMessageId = undefined;
    if (switchedTurn(session)) { session.session.queuedMessages = [message, ...session.session.queuedMessages]; return receipt(saveSession(ctx, session), call.commandId!); }
    session.session.blocks = blocks(session).map(block => block.role === "user" && block.turn?.runId === session.runId ? { ...block, turn: { ...block.turn, lastUserInputAt: ctx.scheduler.now() } } : block);
    session.session.blocks.push({ id: queueId, role: "user", actor: { kind: "user" }, acceptedAt: ctx.scheduler.now(), text: message.text, attachments: message.attachments, noteCard: message.noteCard }); return receipt(saveSession(ctx, session), call.commandId!);
  },
  // Backend D274: the message goes first and the turn stops without pausing the queue, which sends it next.
  "sessions.queue.forceSteer": (ctx, { sessionId, queueId }, { commandId }) => {
    const session = getSession(ctx, sessionId), message = own(ctx, queued(ctx, session, queueId));
    session.session.queuedMessages = [message, ...session.session.queuedMessages!.filter((item) => item.id !== queueId)];
    if (session.session.editingQueuedMessageId === queueId) session.session.editingQueuedMessageId = undefined;
    saveSession(ctx, session);
    if (ctx.slice("turns").has(sessionId)) finish(ctx, sessionId, "stopped");
    const stopped = getSession(ctx, sessionId);
    stopped.session.queueStatus = undefined;
    saveSession(ctx, stopped);
    startQueued(ctx, sessionId);
    return receipt(getSession(ctx, sessionId), commandId!);
  },
  "sessions.undoSend": (ctx, { sessionId, messageId }, { commandId }) => {
    const session = getSession(ctx, sessionId);
    if (!session.session.sending?.some(item => item.id === messageId)) {
      if (blocks(session).some(block => block.id === messageId) || session.session.queuedMessages?.some(item => item.id === messageId)) ctx.fail("conflict", "already_sent", "The message was already sent");
      ctx.fail("not_found", "sending_message_not_found", `Unknown sending message ${messageId}`);
    }
    const created = session.session.sending!.some(item => item.id === messageId && item.created);
    session.session.sending = session.session.sending!.filter(item => item.id !== messageId);
    const undone = receipt(saveSession(ctx, session, false), commandId!);
    if (created) {
      unbindAndKeepSessionBlobs(ctx, sessionId);
      turnMethods["sessions.delete"](ctx, { sessionId, projectId: session.projectId });
    }
    return undone;
  },
  "sessions.usageLimit.update": (ctx, { sessionId, dismiss, resetsAt, resumeAtReset }, { commandId }) => {
    const session = getSession(ctx, sessionId);
    if (!dismiss && resetsAt === undefined && resumeAtReset === undefined) ctx.fail("bad_request", "invalid_params", "No usage limit change");
    // Backend composer::usage_limit: a session without a limit stays unchanged.
    const limit = session.session.usageLimit;
    if (dismiss) session.session.usageLimit = undefined;
    else if (limit) session.session.usageLimit = { ...limit, resetsAt: limit.resetsAt ?? resetsAt, resumeAtReset: resumeAtReset ?? limit.resumeAtReset };
    return receipt(saveSession(ctx, session), commandId!);
  },
  "sessions.update": (ctx, params) => {
    if (params.archived === true) {
      const members = [params.sessionId, ...attachedBelow(ctx, params.sessionId)];
      const working = members.filter((id) => getSession(ctx, id).session.busy && !getSession(ctx, id).archived);
      if (working.length && !params.stopWorking) ctx.fail("conflict", "session_working", `session ${working[0]} is working. Stop it first, or archive it with the stop approved.`);
      working.forEach((id) => stopWork(ctx, id));
    }
    const session = getSession(ctx, params.sessionId);
    if (session.projectId !== params.projectId) ctx.fail("bad_request", "session_in_other_project", "The session belongs to another project");
    if ([params.title, params.attributes, params.archived, params.linkedWorkItem, params.fallbackModels].every((value) => value === undefined)) ctx.fail("bad_request", "invalid_params", "No session change");
    if (params.expectedRevision != null && params.expectedRevision !== session.revision) ctx.fail("conflict", "revision_mismatch", `The session is at revision ${session.revision}`);
    if (params.title !== undefined && params.title !== null) { checkLimit("session_title_chars", 200, Array.from(params.title).length); if (!params.title.trim()) ctx.fail("bad_request", "blank_title", "A title cannot be blank"); session.session.title = params.title.trim(); }
    if (params.attributes) {
      // BE K7: an update writes only the caller's namespace; a key set to null is removed.
      const namespace = `app:${appOf(ctx, params)}`, own = { ...session.attributes?.[namespace] };
      for (const [key, value] of Object.entries(params.attributes)) { if (value === null) delete own[key]; else own[key] = value; }
      const { [namespace]: _previous, ...others } = session.attributes ?? {};
      session.attributes = Object.keys(own).length ? { ...others, [namespace]: own } : others;
    }
    if (params.archived != null && !!session.archived !== params.archived) {
      session.archived = params.archived;
      session.archivedAt = params.archived ? ctx.scheduler.now() : undefined;
      session.archivedBy = undefined;
    }
    // BE core/lifecycle.rs `updated`: an archived session sends nothing it held for an Undo window.
    if (params.archived) session.session.sending = undefined;
    if (params.linkedWorkItem !== undefined) session.session.linkedWorkItem = params.linkedWorkItem;
    if (params.fallbackModels !== undefined) {
      if (params.fallbackModels) checkLimit("fallback_models", 5, params.fallbackModels.length);
      session.session.fallbackModels = params.fallbackModels ?? [];
      session.session.fallbackDisabled = params.fallbackModels?.length === 0;
    }
    const saved = [session];
    if (params.archived != null) {
      // BE bed7e594 core/lifecycle.rs save_patch, delete.rs subtree: depth-first changed descendants only.
      const pending = [session.session.id], seen = new Set<string>();
      while (pending.length) {
        const id = pending.pop()!;
        if (seen.has(id)) continue;
        seen.add(id);
        const children = [...ctx.slice("sessions").values()].filter(value => value.session.parentSessionId === id)
          .sort((a, b) => a.createdAt - b.createdAt || a.session.id.localeCompare(b.session.id));
        pending.push(...children.map(value => value.session.id).reverse());
        if (id === session.session.id) continue;
        const child = getSession(ctx, id);
        if (!!child.archived === params.archived) continue;
        child.archived = params.archived;
        child.archivedAt = params.archived ? ctx.scheduler.now() : undefined;
        child.archivedBy = undefined;
        if (params.archived) child.session.sending = undefined;
        saved.push(child);
      }
    }
    for (const value of saved) saveSession(ctx, value, false);
    const pausedAutomations = params.archived ? pauseDeliveries(ctx, session.app, [params.sessionId, ...attachedBelow(ctx, params.sessionId)]) : [];
    return { ...sessionSummary(session, ctx), ...(pausedAutomations.length ? { pausedAutomations } : {}) };
  },
  "sessions.markSeen": (ctx, { projectId, sessionId }) => {
    const session = getSession(ctx, sessionId);
    if (session.projectId !== projectId) ctx.fail("bad_request", "session_in_other_project", "The session belongs to another project");
    session.seenAt = ctx.scheduler.now();
    saveSession(ctx, session, false);
    return { seenAt: session.seenAt };
  },
  "sessions.delete": (ctx, { sessionId, projectId }) => {
    const session = getSession(ctx, sessionId);
    if (session.projectId !== projectId) ctx.fail("bad_request", "session_in_other_project", "The session belongs to another project");
    const pending = [sessionId], members = new Set<string>();
    while (pending.length) {
      const id = pending.pop()!;
      if (members.has(id)) continue;
      members.add(id);
      const children = [...ctx.slice("sessions").values()].filter((value) => value.session.parentSessionId === id)
        .sort((a, b) => a.createdAt - b.createdAt || a.session.id.localeCompare(b.session.id));
      pending.push(...children.map(value => value.session.id).reverse());
    }
    for (const id of members) keepRunTitles(ctx, id, getSession(ctx, id).session.title);
    for (const id of members) {
      const removed = getSession(ctx, id), project = removed.projectId;
      for (const watcher of ctx.slice("sessions").values()) {
        const entries = ctx.slice("agents").watched.get(watcher.session.id) ?? [];
        const old = entries.find(entry => entry.sessionId === id);
        if (members.has(watcher.session.id) || (removed.session.parentSessionId !== watcher.session.id && !old)) continue;
        ctx.slice("agents").watched.set(watcher.session.id, [...entries.filter(entry => entry.sessionId !== id), {
          sessionId: id, relation: old?.relation ?? "child", reports: old?.reports ?? true,
          tombstone: { title: removed.session.title, createdAt: removed.createdAt, mascot: sessionMascot(removed), harness: removed.session.harness, deletedAt: ctx.scheduler.now(), deletedBy: { kind: "user" }, affected: attachedBelow(ctx, id).length },
        }]);
      }
      ctx.slice("agents").changes.delete(id);
      ctx.slice("agents").baselines.delete(id);
      const turn = ctx.slice("turns").get(id); if (turn) finish(ctx, id, "stopped");
      ctx.slice("sessions").delete(id); ctx.slice("sessionHistory").delete(id);
      releaseSessionBlobs(ctx, id);
      if (ctx.slice("pins").delete(id)) publishPins(ctx, project);
      ctx.slice("usageResumes").get(id)?.(); ctx.slice("usageResumes").delete(id); ctx.slice("usageLookups").delete(id);
      ctx.slice("usageSpent").delete(id);
      ctx.slice("checkpoints").delete(id);
      for (const subscriber of [...ctx.slice("sessionSinks").get(id) ?? []]) subscriber.sink.end("not_found");
      ctx.slice("sessionSinks").delete(id);
      ctx.publish("sessions.list", (params) => params.projectId === project, { kind: "event", data: { kind: "remove", sessionId: id }, cursor: advanceSessionList(ctx, project) });
    }
    removeFolderMembers(ctx, members);
    refreshWatching(ctx);
    const pausedAutomations = pauseDeliveries(ctx, session.app, [...members]);
    return { deleted: true, sessionId, ...(pausedAutomations.length ? { pausedAutomations } : {}) };
  },
} satisfies MockDomain["methods"];
