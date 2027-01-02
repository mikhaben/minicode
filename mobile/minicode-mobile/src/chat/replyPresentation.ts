import { isKnownBlock, type KnownBlock } from '@minicode/protocol';
import { nativeAnswer, type AnsweredQuestion } from './answeredQuestions';
import { deliveredAnswers } from './stickyDelivery';
import { turnCopyText, type AgentTurnView, type ReplyPart } from './turns';

type Prose = Extract<ReplyPart, { kind: 'markdown' }>;
type PresentedPart = ReplyPart | { kind: 'answer'; id: string; answer: AnsweredQuestion } | { kind: 'delivered'; id: string };
type ReplyPresentation = { parts: readonly PresentedPart[]; earlier: readonly Prose[]; copyText: string };
const presented = new WeakMap<AgentTurnView, ReplyPresentation>();

const workBreak = (block: KnownBlock) => block.role === 'tool' && block.kind?.toLowerCase() !== 'tasks' ||
  block.role === 'approval' || block.role === 'reasoning' && !!block.text.trim();

function replyCopy(turn: AgentTurnView): string {
  const blocks = turn.workBlocks ?? turn.blocks;
  let prose = false;
  for (let at = blocks.length - 1; at >= 0; at--) {
    const block = blocks[at]!;
    if (!isKnownBlock(block)) continue;
    if (block.role === 'assistant' && block.text.trim()) prose = true;
    else if (prose && workBreak(block)) {
      return turnCopyText(blocks.filter((item, index) => index > at || item.role === 'tasks'));
    }
  }
  return turn.copyText;
}

export function replyPresentation(turn: AgentTurnView): ReplyPresentation {
  const cached = presented.get(turn);
  if (cached) return cached;

  const media = new Map(turn.parts.filter(part => part.kind !== 'markdown').map(part => [part.id, part]));
  const entries: { part: PresentedPart; activity: number }[] = [];
  let activity = 0, latestProse = 0;
  let run: { id: string; texts: string[]; streaming: boolean } | undefined;
  const flush = () => {
    if (!run) return;
    entries.push({ part: { kind: 'markdown', id: run.id, text: run.texts.join('\n\n'), streaming: run.streaming }, activity });
    run = undefined;
    latestProse = activity;
  };
  for (const block of turn.blocks) {
    if (!isKnownBlock(block)) continue;
    if (block.role === 'assistant' && block.text.trim()) {
      run ??= { id: block.id, texts: [], streaming: false };
      run.texts.push(block.text);
      run.streaming = turn.state === 'running' && !turn.continues && !!block.streaming;
    } else if (block.role === 'system' && block.questionAnswer) {
      const answer = nativeAnswer(block.id, block.questionAnswer);
      if (answer) {
        flush();
        entries.push({ part: { kind: 'answer', id: block.id, answer }, activity });
      }
    } else if (block.role === 'user') {
      if (deliveredAnswers(block).length) {
        flush();
        entries.push({ part: { kind: 'delivered', id: block.id }, activity });
      }
    } else if (workBreak(block)) {
      flush();
      activity++;
    } else {
      const item = media.get(block.id);
      if (item) { flush(); entries.push({ part: item, activity }); }
      else if (block.role === 'system' && (block.notice || block.authRequired)) flush();
    }
  }
  flush();
  const parts: PresentedPart[] = [], earlier: Prose[] = [];
  for (const { part, activity } of entries) {
    if (part.kind === 'markdown' && activity < latestProse) earlier.push(part);
    else parts.push(part);
  }
  const copyText = turn.state !== 'running' && !turn.continues ? replyCopy(turn) : turn.copyText;
  const result = { parts, earlier, copyText };
  presented.set(turn, result);
  return result;
}
