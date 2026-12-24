import { isKnownBlock, type QuestionAnswer, type QuestionAnswerItem, type SessionNote } from '@minicode/protocol';
import type { FeedTurn } from './agentMessageTurns';
import { isStickyDelivery, stickyNoteId } from './stickyDelivery';
import type { UserMessageBlock } from './turns';

type Answer = { prompt: string; selected?: readonly string[]; custom?: string; files?: readonly string[]; header?: string };
export type AnsweredQuestion = { id: string; kind: 'question' | 'decision'; title?: string; from?: string; answers: readonly Answer[] };

const trimmed = (text?: string | null) => text?.trim() || undefined;
const labels = (values?: readonly string[]) => values?.map(value => value.trim()).filter(Boolean);

function answerItem(item: QuestionAnswerItem): Answer | undefined {
  const selected = labels(item.selected), custom = trimmed(item.custom), files = labels(item.files);
  if (!selected?.length && !custom && !files?.length) return undefined;
  return { prompt: item.prompt, header: trimmed(item.header), selected, custom, files };
}

export function nativeAnswer(id: string, answer: QuestionAnswer): AnsweredQuestion | undefined {
  const answers = answer.items.flatMap(item => answerItem(item) ?? []);
  return answers.length ? { id, kind: 'question', title: trimmed(answer.title), from: trimmed(answer.agentName), answers } : undefined;
}

function stickyAnswer(note: SessionNote): AnsweredQuestion | undefined {
  const response = trimmed(note.response);
  if (note.kind === 'question' && note.state === 'answered' && response) {
    const lines = response.split('\n');
    const firstWritten = lines.findIndex(line => !note.choices?.includes(line));
    const selected = lines.slice(0, firstWritten < 0 ? lines.length : firstWritten);
    const custom = firstWritten < 0 ? undefined : lines.slice(firstWritten).join('\n');
    return { id: note.id, kind: 'question', answers: [{ prompt: note.text, selected, custom }] };
  }
  if (note.kind === 'decision' && (note.state === 'approved' || note.state === 'changed')) {
    return { id: note.id, kind: 'decision', answers: [{ prompt: note.text, selected: [note.state === 'approved' ? 'Approved' : 'Changed'], custom: response }] };
  }
  return undefined;
}

const sentAt = (block: UserMessageBlock) => block.startedAt ?? block.acceptedAt ?? block.dispatchedAt;
export const questionPlace = (blockId: string) => `question:${blockId}`;
export const AFTER_TRANSCRIPT = '';
const EMPTY_ANSWERS = new Map<string, readonly AnsweredQuestion[]>();
const stickyViews = new WeakMap<SessionNote, AnsweredQuestion | undefined>();

export function placeStickyAnswers(notes: readonly SessionNote[], turns: readonly FeedTurn[], hasOlder: boolean, previous?: ReadonlyMap<string, readonly AnsweredQuestion[]>): ReadonlyMap<string, readonly AnsweredQuestion[]> {
  const answered = notes.flatMap(note => {
    if (!stickyViews.has(note)) stickyViews.set(note, stickyAnswer(note));
    const item = stickyViews.get(note);
    return item ? [{ note, item }] : [];
  }).sort((a, b) => (a.note.resolvedAt ?? Infinity) - (b.note.resolvedAt ?? Infinity) || a.note.createdAt - b.note.createdAt || a.note.id.localeCompare(b.note.id));
  if (!answered.length) return EMPTY_ANSWERS;
  const rows = new Map<string, AnsweredQuestion[]>();
  const timed: { id: string; at: number; sticky?: readonly string[] }[] = [];
  const deliveries = new Map<string, string>();
  let earliest: number | undefined;
  const addDelivery = (block: UserMessageBlock | undefined, row: string) => {
    for (const message of block?.agentMessages ?? []) {
      const id = stickyNoteId(message);
      if (id && !deliveries.has(id)) deliveries.set(id, row);
    }
  };
  for (const turn of turns) {
    if (turn.kind === 'user') {
      if (turn.packet?.pending || turn.local) continue;
      const at = sentAt(turn.block);
      earliest ??= at ?? undefined;
      if (at != null) timed.push({ id: turn.id, at });
      continue;
    }
    earliest ??= turn.startedAt;
    addDelivery(turn.user, turn.id);
    if (!turn.continuation && turn.user && isStickyDelivery(turn.user)) {
      const at = sentAt(turn.user);
      if (at != null) timed.push({ id: turn.id, at, sticky: turn.user.agentMessages?.flatMap(message => stickyNoteId(message) ?? []) });
    }
    for (const block of turn.blocks) {
      if (!isKnownBlock(block)) continue;
      if (block.role === 'user') addDelivery(block, turn.id);
      if (block.role === 'system' && block.questionAnswer?.answeredAt != null && nativeAnswer(block.id, block.questionAnswer)) {
        timed.push({ id: questionPlace(block.id), at: block.questionAnswer.answeredAt });
      }
    }
  }
  for (const { note, item } of answered) {
    const at = note.resolvedAt;
    if (at != null && hasOlder && earliest != null && at < earliest) continue;
    const anchor = at == null ? deliveries.get(note.id) : timed.find(row => row.at > at || row.at === at && row.sticky?.includes(note.id))?.id;
    if (at == null && !anchor && hasOlder) continue;
    const row = anchor ?? AFTER_TRANSCRIPT;
    const slot = rows.get(row);
    if (slot) slot.push(item);
    else rows.set(row, [item]);
  }
  if (!rows.size) return EMPTY_ANSWERS;
  const same = previous?.size === rows.size && [...rows].every(([id, items]) => {
    const before = previous.get(id);
    return before?.length === items.length && items.every((item, index) => item === before[index]);
  });
  return same ? previous : rows;
}
