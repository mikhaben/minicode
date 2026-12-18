import { useCallback, useEffect, useId, useState, useSyncExternalStore } from 'react';
import { CUSTOM_OPTION_ID, isCustomSelection, type QuestionLike, type QuestionOptionLike } from '@minicode/core';

export type AnswerBinding = {
  id: string;
  prompt: string;
  text: string;
  editable: boolean;
  submitDisabled: boolean;
  focus: boolean;
  filesDraft?: string;
  write(text: string): void;
  submit(): void;
};

export const ANSWER_PLACEHOLDER = 'Type your answer';
export const answerFieldLabel = (prompt: string) => `Other answer: ${prompt}`;

type OtherOption = QuestionOptionLike & { description?: undefined };
export const OTHER_OPTION: OtherOption = { id: CUSTOM_OPTION_ID, label: 'Other' };

export const takesOnlyWrittenAnswer = (question: QuestionLike) => question.allowCustom && !question.options.length;

export function questionOptions<O extends QuestionOptionLike>(question: QuestionLike & { options: readonly O[] }): readonly (O | OtherOption)[] {
  if (takesOnlyWrittenAnswer(question)) return [OTHER_OPTION];
  if (!question.allowCustom || question.options.some(option => isCustomSelection(question, option.id))) return question.options;
  return [...question.options, OTHER_OPTION];
}

export function answeredInComposer(question: QuestionLike, answers: Record<string, string[]>, writtenAnswerPicked: boolean): boolean {
  if (!question.allowCustom) return false;
  if (takesOnlyWrittenAnswer(question)) return writtenAnswerPicked;
  return (answers[question.id] ?? []).some(id => isCustomSelection(question, id));
}

const claims = new Map<string, Map<string, AnswerBinding>>();
const composersInUse = new Set<string>();
const listeners = new Map<string, Set<() => void>>();

function notify(key: string) {
  for (const listener of [...listeners.get(key) ?? []]) listener();
}
function claim(key: string, owner: string, binding: AnswerBinding) {
  const held = claims.get(key) ?? new Map<string, AnswerBinding>();
  claims.set(key, held);
  if (held.get(owner) === binding) return;
  held.set(owner, binding);
  notify(key);
}
function release(key: string, owner: string) {
  const held = claims.get(key);
  if (!held?.delete(owner)) return;
  if (!held.size) claims.delete(key);
  notify(key);
}
function latestClaim(key: string | undefined): AnswerBinding | undefined {
  const held = key === undefined ? [] : [...claims.get(key)?.values() ?? []];
  return held[held.length - 1];
}

export function useComposerAnswer(key: string | undefined): AnswerBinding | undefined;
export function useComposerAnswer<T>(key: string | undefined, select: (answer: AnswerBinding | undefined) => T): T;
export function useComposerAnswer(key: string | undefined, select: (answer: AnswerBinding | undefined) => unknown = answer => answer): unknown {
  const subscribe = useCallback((listener: () => void) => {
    if (key === undefined) return () => {};
    const set = listeners.get(key) ?? new Set<() => void>();
    listeners.set(key, set.add(listener));
    return () => {
      set.delete(listener);
      if (!set.size && listeners.get(key) === set) listeners.delete(key);
    };
  }, [key]);
  return useSyncExternalStore(subscribe, () => select(latestClaim(key)));
}

export function useAnswerClaim(key: string | undefined, binding: AnswerBinding | undefined): void {
  const owner = useId();
  useEffect(() => {
    if (key === undefined) return;
    if (binding) claim(key, owner, binding);
    else release(key, owner);
  }, [key, owner, binding]);
  useEffect(() => () => { if (key !== undefined) release(key, owner); }, [key, owner]);
}

export function useComposerInUse(key: string | undefined, inUse: boolean): void {
  useEffect(() => {
    if (key === undefined || !inUse) return;
    composersInUse.add(key);
    return () => { composersInUse.delete(key); };
  }, [key, inUse]);
}

export function useBindsUnasked(key: string | undefined, question: string): boolean {
  const unasked = () => key === undefined || !composersInUse.has(key);
  const [seen, setSeen] = useState(() => ({ question, unasked: unasked() }));
  if (seen.question === question) return seen.unasked;
  const next = { question, unasked: unasked() };
  setSeen(next);
  return next.unasked;
}
