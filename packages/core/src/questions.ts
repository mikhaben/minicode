/**
 * A harness's clarifying questions, answered one page at a time: a page per question, Continue
 * once it is answered, Skip to leave it unanswered, Back without losing answers, and one reply
 * after the last page. A written answer is the Other option's text and files (`F`, each app's
 * file); it counts only while Other is chosen, and is kept while another option is. Both apps'
 * question cards run on this.
 */

/** The option id the daemon reads a written answer under (harness `questions.rs`). */
export const CUSTOM_OPTION_ID = "__custom__";

/** The daemon's `answer_chars` limit on a written answer (`QuestionReply.custom` in the protocol). */
export const WRITTEN_ANSWER_MAX_CHARS = 10_000;

/** A written answer's length as the daemon counts it: Unicode characters of the trimmed text. */
export function writtenAnswerLength(text: string): number {
  return [...text.trim()].length;
}

export type QuestionOptionLike = { id: string; label: string };

export type QuestionLike = {
  id: string;
  multiSelect: boolean;
  allowCustom: boolean;
  options: readonly QuestionOptionLike[];
};

export type QuestionAnswer<F = unknown> =
  | {
      kind: "answered";
      answers: Record<string, string[]>;
      custom?: Record<string, string>;
      /** Files of the written answers per question id. */
      files?: Record<string, F[]>;
    }
  | { kind: "skipped" };

export type QuestionPages<F = unknown> = {
  step: number;
  /** Chosen option ids per question id. */
  answers: Record<string, string[]>;
  /** Written answers per question id. */
  custom: Record<string, string>;
  /** The files of the written answers per question id. */
  files: Record<string, readonly F[]>;
};

export const FIRST_QUESTION_PAGE: QuestionPages<never> = { step: 0, answers: {}, custom: {}, files: {} };

/** Where a page action leads: another page, or the reply that ends the questions. */
export type QuestionPageMove<F = unknown> = { pages: QuestionPages<F> } | { reply: QuestionAnswer<F> };

/** Whether the question's written answer is chosen: its Other is selected, or nothing is and it takes one. */
export function writtenAnswerChosen(question: QuestionLike, answers: Record<string, string[]>): boolean {
  const selected = answers[question.id] ?? [];
  return selected.length === 0
    ? question.allowCustom
    : selected.some((id) => isCustomSelection(question, id));
}

/** A written answer holds text or files, and no more text than the daemon takes. */
function writtenAnswerReady(text: string | undefined, files: readonly unknown[] | undefined): boolean {
  const length = writtenAnswerLength(text ?? "");
  return (length > 0 || !!files?.length) && length <= WRITTEN_ANSWER_MAX_CHARS;
}

export function questionIsComplete<F>(
  question: QuestionLike,
  answers: Record<string, string[]>,
  custom: Record<string, string> = {},
  files: Record<string, readonly F[]> = {},
): boolean {
  const selected = answers[question.id] ?? [];
  const written = () => writtenAnswerReady(custom[question.id], files[question.id]);
  if (selected.length === 0) return question.allowCustom && written();
  if (!question.multiSelect && selected.length !== 1) return false;
  return selected.every((id) => !isCustomSelection(question, id) || written());
}

/**
 * Skip every question → skipped. Any answered question → answered with those only, each with its
 * written answer only while that is chosen.
 */
export function buildQuestionReply<F>(
  questions: readonly QuestionLike[],
  answers: Record<string, string[]>,
  custom: Record<string, string> = {},
  files: Record<string, readonly F[]> = {},
): QuestionAnswer<F> {
  const answered = questions.filter((question) =>
    questionIsComplete(question, answers, custom, files),
  );
  if (answered.length === 0) return { kind: "skipped" };
  const nextAnswers: Record<string, string[]> = {};
  const nextCustom: Record<string, string> = {};
  const nextFiles: Record<string, F[]> = {};
  for (const question of answered) {
    const selected = answers[question.id];
    if (selected?.length) nextAnswers[question.id] = selected;
    if (!writtenAnswerChosen(question, answers)) continue;
    const text = custom[question.id]?.trim();
    if (text) nextCustom[question.id] = text;
    const attached = files[question.id];
    if (attached?.length) nextFiles[question.id] = [...attached];
  }
  return {
    kind: "answered",
    answers: nextAnswers,
    ...(Object.keys(nextCustom).length > 0 ? { custom: nextCustom } : {}),
    ...(Object.keys(nextFiles).length > 0 ? { files: nextFiles } : {}),
  };
}

/**
 * Whether an option holds the written answer: `CUSTOM_OPTION_ID` or an option labelled "Other",
 * only on a question that accepts typed text. Elsewhere "Other" is an ordinary option, as the
 * daemon reads it (harness `questions.rs` `is_custom_selection`).
 */
export function isCustomSelection(
  question: QuestionLike,
  optionId: string,
): boolean {
  if (!question.allowCustom) return false;
  if (optionId === CUSTOM_OPTION_ID) return true;
  const option = question.options.find((item) => item.id === optionId);
  return !!option && /^other$/i.test(option.label.trim());
}

/** The option a written answer selects: the question's own "Other", else `CUSTOM_OPTION_ID`. */
export function customOptionId(question: QuestionLike): string {
  return (
    question.options.find((option) => isCustomSelection(question, option.id))?.id ??
    CUSTOM_OPTION_ID
  );
}

/** The page shown: its question, position and whether Continue may go on. */
export function questionPage<Q extends QuestionLike, F>(
  questions: readonly Q[],
  pages: QuestionPages<F>,
) {
  const total = questions.length;
  const index = Math.min(pages.step, Math.max(total - 1, 0));
  const question: Q | undefined = questions[index];
  return {
    index,
    total,
    question,
    last: index >= total - 1,
    ready: question ? questionIsComplete(question, pages.answers, pages.custom, pages.files) : false,
  };
}

/** A tap on an option: one choice replaces another; a multi-select toggles it. */
export function chooseQuestionOption<F>(
  pages: QuestionPages<F>,
  question: QuestionLike,
  optionId: string,
): QuestionPages<F> {
  const current = pages.answers[question.id] ?? [];
  let next: string[];
  if (!question.multiSelect) next = [optionId];
  else if (current.includes(optionId)) next = current.filter((id) => id !== optionId);
  else if (isCustomSelection(question, optionId)) {
    next = [...current.filter((id) => !isCustomSelection(question, id)), optionId];
  } else next = [...current, optionId];
  return { ...pages, answers: { ...pages.answers, [question.id]: next } };
}

/** The written answer's option chosen: beside a multi-select's choices, instead of a single one. */
function chooseWritten<F>(pages: QuestionPages<F>, question: QuestionLike): QuestionPages<F> {
  const selected = pages.answers[question.id] ?? [];
  const customId = customOptionId(question);
  const next = question.multiSelect
    ? [...selected.filter((id) => !isCustomSelection(question, id)), customId]
    : [customId];
  return { ...pages, answers: { ...pages.answers, [question.id]: next } };
}

/** Typing a written answer selects it. */
export function writeQuestionAnswer<F>(
  pages: QuestionPages<F>,
  question: QuestionLike,
  text: string,
): QuestionPages<F> {
  const chosen = chooseWritten(pages, question);
  return { ...chosen, custom: { ...pages.custom, [question.id]: text } };
}

/** Attaching files to a written answer selects it, as typing does. */
export function attachQuestionFiles<F>(
  pages: QuestionPages<F>,
  question: QuestionLike,
  files: readonly F[],
): QuestionPages<F> {
  const chosen = chooseWritten(pages, question);
  return { ...chosen, files: { ...pages.files, [question.id]: files } };
}

/** Continue: the next page once this one is answered, the reply after the last. */
export function continueQuestionPage<F>(
  questions: readonly QuestionLike[],
  pages: QuestionPages<F>,
): QuestionPageMove<F> {
  const { index, question, last, ready } = questionPage(questions, pages);
  if (!question || !ready) return { pages };
  if (last) return { reply: buildQuestionReply(questions, pages.answers, pages.custom, pages.files) };
  return { pages: { ...pages, step: index + 1 } };
}

/** Skip: this question goes unanswered; the last page sends whatever the others hold. */
export function skipQuestionPage<F>(
  questions: readonly QuestionLike[],
  pages: QuestionPages<F>,
): QuestionPageMove<F> {
  const { index, question, last } = questionPage(questions, pages);
  if (!question) return { reply: buildQuestionReply(questions, pages.answers, pages.custom, pages.files) };
  const answers = { ...pages.answers };
  const custom = { ...pages.custom };
  const files = { ...pages.files };
  delete answers[question.id];
  delete custom[question.id];
  delete files[question.id];
  if (last) return { reply: buildQuestionReply(questions, answers, custom, files) };
  return { pages: { step: index + 1, answers, custom, files } };
}

/** Back: the previous page, with every answer kept. */
export function previousQuestionPage<F>(
  questions: readonly QuestionLike[],
  pages: QuestionPages<F>,
): QuestionPages<F> {
  const { index } = questionPage(questions, pages);
  return { ...pages, step: Math.max(index - 1, 0) };
}
