import { describe, expect, it } from "vitest";
import {
  CUSTOM_OPTION_ID,
  FIRST_QUESTION_PAGE,
  buildQuestionReply,
  chooseQuestionOption,
  WRITTEN_ANSWER_MAX_CHARS,
  attachQuestionFiles,
  continueQuestionPage,
  isCustomSelection,
  previousQuestionPage,
  questionIsComplete,
  questionPage,
  skipQuestionPage,
  writeQuestionAnswer,
  writtenAnswerLength,
  type QuestionLike,
  type QuestionPageMove,
  type QuestionPages,
} from "./questions";

describe("question answers", () => {
  const question: QuestionLike = { id: "file", multiSelect: false, allowCustom: true, options: [{ id: "a.ts", label: "a.ts" }, { id: "b.ts", label: "b.ts" }] };

  it("requires a selection before continue", () => {
    expect(questionIsComplete(question, {}, {})).toBe(false);
    expect(questionIsComplete(question, { file: ["a.ts"] }, {})).toBe(true);
  });

  it("requires custom text when Other is selected", () => {
    expect(questionIsComplete(question, { file: [CUSTOM_OPTION_ID] }, {})).toBe(false);
    expect(questionIsComplete(question, { file: [CUSTOM_OPTION_ID] }, { file: "c.ts" })).toBe(true);
  });
});

describe("buildQuestionReply", () => {
  const questions: QuestionLike[] = [
    { id: "language", multiSelect: false, allowCustom: true, options: [{ id: "TypeScript", label: "TypeScript" }, { id: "JavaScript", label: "JavaScript" }] },
    { id: "files", multiSelect: true, allowCustom: true, options: [{ id: "a.ts", label: "a.ts" }, { id: "b.ts", label: "b.ts" }] },
  ];

  it("skips the whole prompt when no question was answered", () => {
    expect(buildQuestionReply(questions, {}, {})).toEqual({ kind: "skipped" });
  });

  it("keeps answers for questions that were filled and drops skipped ones", () => {
    expect(buildQuestionReply(questions, { files: ["a.ts", "b.ts"] }, {})).toEqual({ kind: "answered", answers: { files: ["a.ts", "b.ts"] } });
  });

  it("includes every completed question", () => {
    expect(buildQuestionReply(questions, { language: [CUSTOM_OPTION_ID], files: ["a.ts"] }, { language: "Python" })).toEqual({
      kind: "answered",
      answers: { language: [CUSTOM_OPTION_ID], files: ["a.ts"] },
      custom: { language: "Python" },
    });
  });
});

// Claude's AskUserQuestion keys answers by the full question text, so ids are long and kept as given.
const scope: QuestionLike = { id: "Which part of the sidebar should change first, given the review notes from yesterday?", multiSelect: false, allowCustom: true, options: [{ id: "rows", label: "Rows" }, { id: "header", label: "Header" }] };
const checks: QuestionLike = { id: "checks", multiSelect: true, allowCustom: true, options: [{ id: "unit", label: "Unit" }, { id: "e2e", label: "E2E" }, { id: "visual", label: "Visual" }] };
const naming: QuestionLike = { id: "naming", multiSelect: false, allowCustom: true, options: [{ id: "short", label: "Short" }, { id: "other-name", label: "Other" }] };
const ship: QuestionLike = { id: "ship", multiSelect: false, allowCustom: false, options: [{ id: "now", label: "Now" }, { id: "later", label: "Later" }] };
const four = [scope, checks, naming, ship];

function pagesOf(move: QuestionPageMove): QuestionPages {
  if (!("pages" in move)) throw new Error(`Expected another page, got ${JSON.stringify(move.reply)}`);
  return move.pages;
}

describe("question pages", () => {
  // Defect: Continue moves on from an unanswered page, or never leaves an answered one.
  it("advances only once the page is answered", () => {
    let pages = FIRST_QUESTION_PAGE;
    expect(questionPage(four, pages)).toMatchObject({ index: 0, total: 4, question: scope, last: false, ready: false });
    expect(continueQuestionPage(four, pages)).toEqual({ pages });
    pages = chooseQuestionOption(pages, scope, "rows");
    expect(questionPage(four, pages).ready).toBe(true);
    pages = pagesOf(continueQuestionPage(four, pages));
    expect(questionPage(four, pages)).toMatchObject({ index: 1, question: checks, ready: false });
  });

  // Defect: Back clears the answers of the page it leaves or returns to.
  it("goes back with every answer kept", () => {
    let pages = chooseQuestionOption(FIRST_QUESTION_PAGE, scope, "header");
    pages = pagesOf(continueQuestionPage(four, pages));
    pages = chooseQuestionOption(pages, checks, "unit");
    pages = previousQuestionPage(four, pages);
    expect(questionPage(four, pages)).toMatchObject({ index: 0, ready: true });
    expect(pages.answers).toEqual({ [scope.id]: ["header"], checks: ["unit"] });
    pages = pagesOf(continueQuestionPage(four, pages));
    expect(questionPage(four, pages)).toMatchObject({ index: 1, ready: true });
    expect(previousQuestionPage(four, previousQuestionPage(four, pages)).step).toBe(0);
  });

  // Defect: a multi-select replaces instead of toggling, or keeps two written answers.
  it("toggles multi-select choices", () => {
    let pages = chooseQuestionOption(FIRST_QUESTION_PAGE, checks, "unit");
    pages = chooseQuestionOption(pages, checks, "visual");
    expect(pages.answers.checks).toEqual(["unit", "visual"]);
    pages = chooseQuestionOption(pages, checks, "unit");
    expect(pages.answers.checks).toEqual(["visual"]);
    pages = writeQuestionAnswer(pages, checks, "Screenshots");
    pages = writeQuestionAnswer(pages, checks, "Screenshots on iOS");
    expect(pages.answers.checks).toEqual(["visual", CUSTOM_OPTION_ID]);
    expect(pages.custom.checks).toBe("Screenshots on iOS");
  });

  // Defect: a written answer stays unselected, or is not sent under the question's own "Other".
  it("selects a written answer instead of a single choice", () => {
    let pages = chooseQuestionOption(FIRST_QUESTION_PAGE, naming, "short");
    pages = writeQuestionAnswer(pages, naming, "Descriptive");
    expect(pages.answers.naming).toEqual(["other-name"]);
    expect(questionIsComplete(naming, pages.answers, pages.custom)).toBe(true);
    pages = writeQuestionAnswer(pages, naming, "   ");
    expect(questionIsComplete(naming, pages.answers, pages.custom)).toBe(false);
    pages = writeQuestionAnswer(FIRST_QUESTION_PAGE, scope, "The footer");
    expect(pages.answers[scope.id]).toEqual([CUSTOM_OPTION_ID]);
  });

  // Defect: picking another option loses what was typed in Other, or sends it although Other is
  // no longer chosen.
  it("keeps a written answer while another option is chosen and sends it only with Other", () => {
    let pages = writeQuestionAnswer(FIRST_QUESTION_PAGE, naming, "Descriptive");
    pages = attachQuestionFiles(pages, naming, ["shot.png"]);
    pages = chooseQuestionOption(pages, naming, "short");
    expect(pages.custom.naming).toBe("Descriptive");
    expect(pages.files.naming).toEqual(["shot.png"]);
    expect(continueQuestionPage([naming], pages)).toEqual({ reply: { kind: "answered", answers: { naming: ["short"] } } });
    pages = chooseQuestionOption(pages, naming, "other-name");
    expect(continueQuestionPage([naming], pages)).toEqual({
      reply: { kind: "answered", answers: { naming: ["other-name"] }, custom: { naming: "Descriptive" }, files: { naming: ["shot.png"] } },
    });
    let multi = writeQuestionAnswer(chooseQuestionOption(FIRST_QUESTION_PAGE, checks, "unit"), checks, "Screens");
    multi = chooseQuestionOption(multi, checks, CUSTOM_OPTION_ID);
    expect(continueQuestionPage([checks], multi)).toEqual({ reply: { kind: "answered", answers: { checks: ["unit"] } } });
  });

  // Defect: Continue stays disabled for an Other answer made only of files, or opens for an empty one.
  it("takes files alone as a written answer", () => {
    let pages = chooseQuestionOption(FIRST_QUESTION_PAGE, naming, "other-name");
    expect(questionPage([naming], pages).ready).toBe(false);
    pages = attachQuestionFiles(pages, naming, []);
    expect(questionPage([naming], pages).ready).toBe(false);
    pages = attachQuestionFiles(pages, naming, ["shot.png"]);
    expect(questionPage([naming], pages).ready).toBe(true);
    expect(continueQuestionPage([naming], pages)).toEqual({
      reply: { kind: "answered", answers: { naming: ["other-name"] }, files: { naming: ["shot.png"] } },
    });
    expect(attachQuestionFiles(FIRST_QUESTION_PAGE, checks, ["a.png"]).answers.checks).toEqual([CUSTOM_OPTION_ID]);
  });

  // The daemon refuses a written answer over 10,000 characters (`answer_chars`), counted as Unicode
  // characters. Defect: Continue sends an answer the daemon refuses, or refuses one it would take.
  it("holds Continue while the written answer is over the daemon's limit", () => {
    const emoji = "😀".repeat(WRITTEN_ANSWER_MAX_CHARS);
    expect(writtenAnswerLength(` ${emoji} `)).toBe(WRITTEN_ANSWER_MAX_CHARS);
    let pages = writeQuestionAnswer(FIRST_QUESTION_PAGE, naming, emoji);
    expect(questionPage([naming], pages).ready).toBe(true);
    pages = writeQuestionAnswer(pages, naming, `${emoji}!`);
    expect(questionPage([naming], pages).ready).toBe(false);
  });

  // The daemon refuses typed text for a question without allowCustom and reads its "Other" as an
  // ordinary option (harness questions.rs). Defect: that "Other" waits for text the user can't send.
  it("treats an option labelled Other as ordinary when the question takes no typed text", () => {
    const tool: QuestionLike = { id: "tool", multiSelect: true, allowCustom: false, options: [{ id: "pnpm", label: "pnpm" }, { id: "other", label: "Other" }] };
    expect(isCustomSelection(tool, "other")).toBe(false);
    let pages = chooseQuestionOption(FIRST_QUESTION_PAGE, tool, "pnpm");
    pages = chooseQuestionOption(pages, tool, "other");
    expect(pages.answers.tool).toEqual(["pnpm", "other"]);
    expect(continueQuestionPage([tool], pages)).toEqual({ reply: { kind: "answered", answers: { tool: ["pnpm", "other"] } } });
    expect(isCustomSelection(naming, "other-name")).toBe(true);
  });

  // Defect: Skip keeps the skipped question's answer, or skipping the last page loses the others.
  it("skips one question and sends the rest", () => {
    let pages = chooseQuestionOption(FIRST_QUESTION_PAGE, scope, "rows");
    pages = pagesOf(continueQuestionPage(four, pages));
    pages = chooseQuestionOption(pages, checks, "e2e");
    pages = pagesOf(skipQuestionPage(four, pages));
    expect(questionPage(four, pages)).toMatchObject({ index: 2, question: naming });
    expect(pages.answers).toEqual({ [scope.id]: ["rows"] });
    pages = attachQuestionFiles(writeQuestionAnswer(pages, naming, "Long"), naming, ["a.png"]);
    pages = pagesOf(skipQuestionPage(four, { ...pages, step: 2 }));
    expect([pages.custom, pages.files]).toEqual([{}, {}]);
    pages = { ...pages, step: 2 };
    pages = chooseQuestionOption(pages, naming, "short");
    pages = pagesOf(continueQuestionPage(four, pages));
    expect(skipQuestionPage(four, pages)).toEqual({ reply: { kind: "answered", answers: { [scope.id]: ["rows"], naming: ["short"] } } });
    expect(skipQuestionPage([ship], FIRST_QUESTION_PAGE)).toEqual({ reply: { kind: "skipped" } });
  });

  // Defect: one question shows a position, or its Continue waits for a page that never comes.
  it("treats a single question as the last page", () => {
    expect(questionPage([ship], FIRST_QUESTION_PAGE)).toMatchObject({ index: 0, total: 1, last: true });
    const pages = chooseQuestionOption(FIRST_QUESTION_PAGE, ship, "later");
    expect(continueQuestionPage([ship], pages)).toEqual({ reply: { kind: "answered", answers: { ship: ["later"] } } });
  });

  // The Mac's reply for these inputs, before both apps shared it. Defect: paging changes what the daemon receives.
  it("sends every page's answer in one reply", () => {
    let pages = chooseQuestionOption(FIRST_QUESTION_PAGE, scope, "rows");
    pages = pagesOf(continueQuestionPage(four, pages));
    pages = chooseQuestionOption(pages, checks, "unit");
    pages = writeQuestionAnswer(pages, checks, " Screenshots ");
    pages = pagesOf(continueQuestionPage(four, pages));
    pages = chooseQuestionOption(pages, naming, "other-name");
    expect(questionPage(four, pages).ready).toBe(false);
    pages = writeQuestionAnswer(pages, naming, "Descriptive");
    pages = pagesOf(continueQuestionPage(four, pages));
    pages = chooseQuestionOption(pages, ship, "now");
    const reply = {
      kind: "answered",
      answers: { [scope.id]: ["rows"], checks: ["unit", CUSTOM_OPTION_ID], naming: ["other-name"], ship: ["now"] },
      custom: { checks: "Screenshots", naming: "Descriptive" },
    };
    expect(continueQuestionPage(four, pages)).toEqual({ reply });
    expect(buildQuestionReply(four, pages.answers, pages.custom)).toEqual(reply);
  });
});
