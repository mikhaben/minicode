import { agentEnvelope } from './agents';
import { backgroundWaitStatus, backgroundWorkOf, workItemsOfBlocks, workStatus, type BackgroundWork, type WorkStatus } from './workStatus';
import { compactionHasMessage, isCompactionTurn } from './compact';
import { runningTurnStart } from './runningTurn';
import { sentPlace } from './followUp';
import { stoppedBeforeSending, turnCopyText as coreTurnCopyText, turnNoteBlockId as coreTurnNoteBlockId } from './transcript';
import { approvalRequest } from './sessionRequests';
import { isKnownBlock, type ApprovalDecision, type Block, type KnownBlock, type PendingQuestion, type SendingMessage, type Session, type SessionSendParams, type UsageLimit, type Wake } from '@minicode/protocol';

type Known<R extends KnownBlock['role']> = Extract<KnownBlock, { role: R }>;
export type UserMessageBlock = Known<'user'>;

export type TurnRequest =
  | { kind: 'approval'; requestId: string; runId?: string; title: string; command?: string; decided?: ApprovalDecision }
  | { kind: 'question'; runId?: string; question: PendingQuestion };
/** What an agent turn shows in the chat, in transcript order: prose runs, task lists and generated images. */
export type ReplyPart =
  | { kind: 'markdown'; id: string; text: string; streaming: boolean }
  | { kind: 'tasks'; id: string; block: Known<'tasks'> }
  | { kind: 'image'; id: string; block: Known<'image'> }
  | { kind: 'visual'; id: string; block: Known<'visual'> };

/**
 * A message the user sent, or one another session sent (`envelope`, D237): a task or message shows
 * its body from its sender, and a report has no bubble in the chat.
 */
export type UserTurnView = { kind: 'user'; local?: true; id: string; block: UserMessageBlock; copyText: string; noteBlockId: string; envelope?: AgentEnvelope };
export type AgentEnvelope = NonNullable<ReturnType<typeof agentEnvelope>>;
export type AgentTurnView = {
  kind: 'agent';
  /** A reply segment after a steer shares the original turn's header and agent placement. */
  continuation?: true;
  /** Another steer and reply segment follow; completion actions belong to the final segment. */
  continues?: true;
  /** Work spans every segment of the same turn, including tools before a steer. */
  workBlocks?: readonly Block[];
  /** `agent:` plus the initiating message/block id, or the steer id for a continuation segment. */
  id: string;
  state: 'running' | 'done' | 'stopped' | 'failed';
  /** The model's id, and the name the turn recorded for it, which a catalog without the model falls back to. */
  harness: string; model: string; modelName?: string;
  startedAt?: number; durationMs?: number;
  runId?: string;
  /** The message that started the turn; Retry sends it again (D19). */
  user?: UserMessageBlock;
  /** The turn's visible reply; the chat never shows tools, thinking or status lines. */
  parts: readonly ReplyPart[];
  streaming: boolean;
  /** D78: assistant and tasks text joined by blank lines, as the desktop copies a turn. */
  copyText: string;
  /** D78: the last assistant or tasks block with text; a note on the turn records it as `sourceBlockId`. */
  noteBlockId?: string;
  request?: TurnRequest;
  /** The last turn runs (core `runningTurnStart`, the desktop's rule too) and its `request` waits on the user: the chat shows it after everything else until it is decided. */
  requestOpen?: true;
  /** The work the agent left running in the background that this, the last turn, waits on, while it runs or once it ended. */
  background?: BackgroundWork;
  /** Nobody typed the turn's message: the agent or the daemon started it (backend W1), and its line heads the turn instead of a bubble. */
  wake?: Wake;
  limit?: UsageLimit;
  /** The provider's retry while this, the last turn, runs (`Session.providerRetry`). */
  retry?: string;
  error?: { message: string; detail?: string; at?: number; startTimedOut?: true };
  /** The notices in the turn a reader must not miss, each after the `at` reply parts before it, as the desktop shows them: a quit cut it short, or an error the failed card doesn't already say. */
  notices?: readonly TurnNotice[];
  /** A system line in the turn says the harness needs the user to sign in again. */
  authRequired?: true;
  compact?: true;
  blocks: readonly Block[];
};
export type Turn = UserTurnView | AgentTurnView;
export type TurnNotice = { id: string; kind: 'interrupt' | 'error'; text: string; at: number; startTimedOut?: true };

/**
 * A message on its way, from this phone or held by the machine, as the turn its echo will be
 * (D109): the daemon gives the user block the command's id (`decide.rs` `start_turn`), so both are
 * turn `user:<commandId>` and the row stays the same when the echo replaces it.
 */
export function sentTurn(commandId: string, params: Pick<SessionSendParams, 'text' | 'attachments' | 'presentation'>): UserTurnView {
  const block: UserMessageBlock = {
    id: commandId, role: 'user', text: params.text, turn: { runId: '', state: 'submitted' },
    ...(params.attachments?.length ? { attachments: params.attachments } : {}), ...(params.presentation?.noteCard ? { noteCard: params.presentation.noteCard } : {}),
  };
  return { kind: 'user', local: true, id: `user:${commandId}`, block, copyText: block.text, noteBlockId: commandId };
}
/**
 * The running turn a sent message starts, shown with it from the tap through the machine's hold
 * until the echo, whose turn has the same id (`agent:<commandId>`), so the chat never reads idle between them.
 */
export function sentReply(sent: UserTurnView, harness: string, model: string): AgentTurnView {
  return { kind: 'agent', id: `agent:${sent.block.id}`, state: 'running', harness, model, user: sent.block, parts: [], streaming: false, copyText: '', blocks: [] };
}

/** The turn's readable text and note anchor, shared with desktop. */
export function turnCopyText(blocks: readonly Block[]): string {
  return coreTurnCopyText(blocks);
}
export function turnNoteBlockId(blocks: readonly Block[]): string | undefined {
  return coreTurnNoteBlockId(blocks);
}

type NoticeBlock = Known<'system'> & { notice: 'interrupt' | 'error' };
function isNotice(block: KnownBlock): block is NoticeBlock {
  return block.role === 'system' && (block.notice === 'interrupt' || block.notice === 'error');
}
function failureOf(known: readonly KnownBlock[], state: AgentTurnView['state']): NoticeBlock | undefined {
  const last = known.slice().reverse().find(block => block.role === 'system' && block.notice === 'error');
  return state === 'failed' && last && isNotice(last) ? last : undefined;
}

/**
 * The chat's reply: consecutive prose joins into one Markdown run; task lists, plans and images
 * break it, and so does a notice, which keeps its place among the parts as the desktop's row does.
 */
function replyOf(known: readonly KnownBlock[], running: boolean, failure: NoticeBlock | undefined): { parts: ReplyPart[]; notices: TurnNotice[]; failureAt?: number } {
  const parts: ReplyPart[] = [];
  const notices: TurnNotice[] = [];
  let failureAt: number | undefined;
  let run: { id: string; texts: string[]; streaming: boolean } | undefined;
  const flush = () => { if (run) parts.push({ kind: 'markdown', id: run.id, text: run.texts.join('\n\n'), streaming: run.streaming && running }); run = undefined; };
  for (const block of known) {
    if (block.role === 'assistant' && block.text.trim()) {
      run ??= { id: block.id, texts: [], streaming: false };
      run.texts.push(block.text);
      run.streaming = !!block.streaming;
    } else if (block.role === 'tasks' && block.items.some(item => item.status !== 'unknown')) { flush(); parts.push({ kind: 'tasks', id: block.id, block }); }
    else if (block.role === 'image') { flush(); parts.push({ kind: 'image', id: block.id, block }); }
    else if (block.role === 'visual') { flush(); parts.push({ kind: 'visual', id: block.id, block }); }
    else if (isNotice(block)) {
      flush();
      if (block === failure) failureAt = parts.length;
      else notices.push({ id: block.id, kind: block.notice, text: block.text, at: parts.length, ...(block.startTimedOut ? { startTimedOut: true as const } : {}) });
    }
  }
  flush();
  return { parts, notices, ...(failureAt !== undefined ? { failureAt } : {}) };
}

function agentState(user: UserMessageBlock | undefined, session: Session, last: boolean): AgentTurnView['state'] {
  switch (user?.turn?.state) {
    case 'submitted': case 'running': return 'running';
    case 'settled': return 'done';
    case 'failed': return 'failed';
    case 'stopped': case 'interrupted': return 'stopped';
    default: return last && session.busy ? 'running' : 'done';
  }
}


type Inputs = { user?: Block; blocks: readonly Block[]; context: string };
const inputs = new WeakMap<Turn, Inputs>();
function same<T>(a: readonly T[], b: readonly T[]) { return a.length === b.length && a.every((item, index) => item === b[index]); }

function agentTurn(user: UserMessageBlock | undefined, blocks: readonly Block[], session: Session, last: boolean, compact: boolean, running: boolean): AgentTurnView | undefined {
  const state = agentState(user, session, last);
  const pending = last ? session.pendingQuestion ?? undefined : undefined;
  const limit = last ? session.usageLimit ?? undefined : undefined;
  const background = last ? backgroundWorkOf(session) : undefined;
  const wake = user?.wake ?? undefined;
  // A compaction or a wake stays even when the harness wrote nothing for it: its line is all that shows of it.
  if (!compact && !wake && !blocks.length && state === 'done' && !pending && !limit) return undefined;
  const first = user ?? blocks[0];
  const known = blocks.filter(isKnownBlock);
  const runId = user?.turn?.runId;
  // The card shows the request still waiting, else the last one decided.
  let request: TurnRequest | undefined, waiting: TurnRequest | undefined;
  for (const block of known) {
    const found = approvalRequest(block, runId, session.cwd);
    if (found) { request = found; if (!found.decided) waiting = found; }
  }
  request = waiting ?? request;
  if (pending && !waiting) {
    request = { kind: 'question', ...(runId ? { runId } : {}), question: pending };
  }
  const requestOpen = last && running && !!request && !(request.kind === 'approval' && request.decided);
  const failure = failureOf(known, state);
  const { parts, notices, failureAt } = replyOf(known, state === 'running', failure);
  const lastMarkdown = parts.slice().reverse().find(part => part.kind === 'markdown');
  const error = state === 'failed' ? { message: user?.turn?.error || 'The turn failed', ...(failure ? { detail: failure.text } : {}), ...(failureAt !== undefined ? { at: failureAt } : {}), ...(failure?.startTimedOut ? { startTimedOut: true as const } : {}) } : undefined;
  const retry = last && state === 'running' ? session.providerRetry?.trim() || undefined : undefined;
  const authRequired = known.some(block => block.role === 'system' && !!block.authRequired);
  const noteBlockId = turnNoteBlockId(blocks);
  const startedAt = user?.startedAt ?? user?.acceptedAt ?? user?.dispatchedAt ?? undefined;
  return {
    kind: 'agent', id: `agent:${first.id}`, state,
    harness: user?.turnModel?.harness ?? session.harness, model: user?.turnModel?.id ?? session.model, ...(user?.turnModel ? { modelName: user.turnModel.name } : {}),
    ...(startedAt != null ? { startedAt } : {}), ...(user?.durationMs != null ? { durationMs: user.durationMs } : {}),
    ...(runId ? { runId } : {}), ...(user ? { user } : {}),
    parts, streaming: lastMarkdown?.kind === 'markdown' && lastMarkdown.streaming && parts[parts.length - 1] === lastMarkdown,
    copyText: turnCopyText(blocks), ...(noteBlockId ? { noteBlockId } : {}),
    ...(request ? { request } : {}), ...(requestOpen ? { requestOpen: true as const } : {}), ...(background ? { background } : {}), ...(limit ? { limit } : {}), ...(retry ? { retry } : {}), ...(error ? { error } : {}), ...(notices.length ? { notices } : {}), ...(authRequired ? { authRequired: true as const } : {}),
    ...(compact ? { compact: true as const } : {}), ...(wake ? { wake } : {}), blocks,
  };
}

/** A steer segment's own reply and notices; the failed card's detail sits where its line is, or after the parts in a segment without it. */
function segmentReply(turn: AgentTurnView, all: readonly Block[], blocks: readonly Block[], final: boolean): Pick<AgentTurnView, 'parts' | 'notices' | 'error'> {
  const { parts, notices, failureAt } = replyOf(blocks.filter(isKnownBlock), turn.state === 'running' && final, failureOf(all.filter(isKnownBlock), turn.state));
  const own = notices.length ? notices : undefined;
  if (!turn.error) return { parts, notices: own };
  const { at: _wholeTurnAt, ...error } = turn.error;
  return { parts, notices: own, error: failureAt !== undefined ? { ...error, at: failureAt } : error };
}

/** The request the last turn waits on, which the chat shows last until it is decided. */
export function openRequest(turns: readonly Turn[]): TurnRequest | undefined {
  const last = turns.slice().reverse().find(turn => turn.kind === 'agent');
  return last?.kind === 'agent' && last.requestOpen ? last.request : undefined;
}

/**
 * The turn's work status (core `workStatus`): what it is doing now while it runs, what it added
 * up to once it ends, and what it waits on once it ended over background work (backend W10).
 */
export function turnStatus(turn: AgentTurnView): WorkStatus {
  if (turn.state === 'stopped' && stoppedBeforeSending(turn.user?.turn)) return { key: 'not-sent', label: 'Stopped before sending', live: false, wave: false };
  if (turn.state === 'running' && turn.compact) return { key: 'compacting', label: 'Compacting context…', live: true, wave: true };
  if (turn.state !== 'running' && turn.background) return backgroundWaitStatus(turn.background);
  return workStatus(workItemsOfBlocks(turn.workBlocks ?? turn.blocks), { live: turn.state === 'running', question: turn.request?.kind === 'question', ...(turn.background ? { background: turn.background } : {}) });
}

type Group = { user?: UserMessageBlock; steers: { block: UserMessageBlock; at: number }[]; blocks: Block[] };
/** A message sent into a running turn: it has no turn of its own (UserBlock.turn, D206), so it belongs to the turn it steered. */
function isSteer(block: UserMessageBlock, group: Group): boolean {
  return !block.turn && !block.draft && !!group.user?.turn;
}

/**
 * The transcript as user and agent turns (D44, D78). A steer divides its turn's reply at its
 * canonical block position; reply segments share one header and one completion row.
 * A compaction, whose block the daemon marks `compaction`, is its agent turn alone, marked `compact`;
 * so is a wake, whose message nobody typed, marked `wake`.
 * A turn whose blocks, user message and session inputs are the same objects as in `previous` is
 * that previous object, and the result is `previous` itself when nothing changed, so memoized turn
 * rows skip a delta that did not touch them.
 */
/** Each session object's turns, so a reopened chat reuses them instead of grouping again. */
const sessionTurns = new WeakMap<Session, readonly Turn[]>();
/** `groupTurns` over the session's blocks, once per session object; `previous` keeps unchanged turns across deltas. */
export function turnsOfSession(session: Session, previous?: readonly Turn[]): readonly Turn[] {
  const known = sessionTurns.get(session);
  if (known) return known;
  const turns = groupTurns(session.blocks ?? [], session, previous);
  sessionTurns.set(session, turns);
  return turns;
}

export function groupTurns(blocks: readonly Block[], session: Session, previous?: readonly Turn[], inlineSteer?: (block: UserMessageBlock) => boolean): readonly Turn[] {
  const groups: Group[] = [];
  let current: Group = { steers: [], blocks: [] };
  for (const block of blocks) {
    if (isKnownBlock(block) && block.role === 'user') {
      if (isSteer(block, current)) {
        if (inlineSteer?.(block)) current.blocks.push(block);
        else current.steers.push({ block, at: current.blocks.length });
        continue;
      }
      if (current.user || current.blocks.length) groups.push(current);
      current = { user: block, steers: [], blocks: [] };
    } else current.blocks.push(block);
  }
  if (current.user || current.blocks.length) groups.push(current);
  const known = new Map((previous ?? []).map(turn => [turn.id, turn]));
  const running = runningTurnStart(blocks, !!session.busy) >= 0;
  const userTurn = (block: UserMessageBlock): UserTurnView => {
    const id = `user:${block.id}`;
    const old = known.get(id);
    if (old?.kind === 'user' && old.block === block) return old;
    const envelope = agentEnvelope(block);
    return { kind: 'user', id, block, copyText: envelope?.body ?? block.text, noteBlockId: block.id, ...(envelope ? { envelope } : {}) };
  };
  const turns: Turn[] = [];
  groups.forEach((group, index) => {
    const last = index === groups.length - 1;
    const compact = !!group.user && isCompactionTurn(group.user);
    if (group.user && !(compact && !compactionHasMessage(group.user)) && !group.user.wake) turns.push(userTurn(group.user));
    const context = `${session.harness}\n${session.model}\n${last ? `${!!session.busy}\n${JSON.stringify(session.pendingQuestion ?? null)}\n${JSON.stringify(session.usageLimit ?? null)}\n${JSON.stringify(session.backgroundTasks ?? [])}\n${session.backgroundAgents ?? 0}\n${session.providerRetry ?? ''}` : ''}`;
    let full: AgentTurnView | undefined;
    for (let segment = 0; segment <= group.steers.length; segment++) {
      const before = group.steers[segment - 1], after = group.steers[segment];
      if (before) turns.push(userTurn(before.block));
      const id = `agent:${(before?.block ?? group.user ?? group.blocks[0]).id}`;
      const signature = `${context}\n${before?.at ?? 0}:${after?.at ?? group.blocks.length}:${!!before}:${!!after}`;
      const old = known.get(id), was = old && inputs.get(old);
      if (old && was && was.user === group.user && was.context === signature && same(was.blocks, group.blocks)) { turns.push(old); continue; }
      const turn = full ??= agentTurn(group.user, group.blocks, session, last, compact, last && running);
      if (!turn) continue;
      const blocks = group.steers.length ? group.blocks.slice(before?.at ?? 0, after?.at ?? group.blocks.length) : group.blocks;
      const next: AgentTurnView = group.steers.length ? {
        ...turn, ...segmentReply(turn, group.blocks, blocks, !after), id, blocks, workBlocks: group.blocks,
        streaming: !after && turn.streaming,
        ...(before ? { continuation: true } : {}), ...(after ? { continues: true } : {}),
      } : turn;
      inputs.set(next, { user: group.user, blocks: group.blocks, context: signature });
      turns.push(next);
    }
  });
  return previous && same(previous, turns) ? previous : turns;
}

/**
 * The messages the machine still holds (backend D276): not refused, and not yet in the transcript
 * or the queue, as when the sync that brings its turn still lists it.
 */
export function heldMessages(session: Session): SendingMessage[] {
  return (session.sending ?? []).filter(message => !message.refused && !session.blocks?.some(block => block.id === message.id)
    && !session.queuedMessages?.some(queued => queued.id === message.id));
}

/**
 * Where the machine puts a message it holds (backend D276) when its window ends, by the session
 * as it is now: while a turn runs, into it or the queue as the follow-up choice the machine stored
 * on it says, whatever command carried it, else as a turn; an edited resend stays an edit.
 */
export function heldPlace(message: SendingMessage, busy: boolean, harness: string, compacting: boolean, switchingHarness: boolean): ReturnType<typeof sentPlace> {
  const behavior = message.followUp ?? 'steer';
  return sentPlace({ busy, behavior, harness, resendEdited: message.method === 'editLastTurn', compacting, switchingHarness });
}
