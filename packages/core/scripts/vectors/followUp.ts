import { editHoldNotice, editHoldNow, type EditHold, followUpMethod, queuedEditChanged, sentPlace } from "../../src/followUp";
import { CONTINUE_PROMPT } from "../../src/rateLimits";

const vectorFile = (cases: { input: unknown; output: unknown }[]) => `${JSON.stringify(cases, null, 2)}\n`;

const BEHAVIORS = ["steer", "queue", undefined] as const;
const SEND_INPUTS = [false, true].flatMap((busy) => BEHAVIORS.flatMap((behavior) => (["claude", "codex", "opencode", "pi", "antigravity"] as const).flatMap((harness) =>
  [false, true].map((resendEdited) => ({ busy, ...(behavior ? { behavior } : {}), harness, resendEdited })))));

type WireHold = { kind: "asking"; connection: string } | { kind: "held"; connection: string; seen: boolean } | { kind: "unheld"; elsewhere: boolean };
const HOLDS: WireHold[] = [
  { kind: "asking", connection: "c1" },
  { kind: "held", connection: "c1", seen: false },
  { kind: "held", connection: "c1", seen: true },
  { kind: "unheld", elsewhere: false },
  { kind: "unheld", elsewhere: true },
];
const EDIT_HOLD_INPUTS = HOLDS.flatMap((hold) => ["c1", "c2"].flatMap((connection) =>
  ["q1", "q2", null].map((editingId) => ({ hold, id: "q1", connection, editingId }))));

const EDIT_CHANGED_INPUTS = [
  { before: { text: "Run the tests", files: ["a.png"] }, after: { text: "Run the tests ", files: ["a.png"] } },
  { before: { text: "Run the tests", files: ["a.png"] }, after: { text: "\uFEFFRun the tests\u00A0", files: ["a.png"] } },
  { before: { text: "Run the tests", files: ["a.png"] }, after: { text: "Run the tests\u0085", files: ["a.png"] } },
  { before: { text: "Run the tests", files: ["a.png"] }, after: { text: "Run the tests twice", files: ["a.png"] } },
  { before: { text: "Run the tests", files: ["a.png"] }, after: { text: "Run the tests", files: [] } },
  { before: { text: "Run the tests", files: ["a.png", "b.png"] }, after: { text: "Run the tests", files: ["b.png", "a.png"] } },
];

export const FOLLOW_UP_VECTORS: Record<string, () => string> = {
  "follow-up/send": () =>
    vectorFile([
      ...SEND_INPUTS.map((input) => {
        const send = { ...input, behavior: input.behavior };
        return { input, output: { method: followUpMethod(send), place: sentPlace(send) } };
      }),
      { input: { continue: true }, output: { text: CONTINUE_PROMPT } },
    ]),
  "follow-up/edit-hold": () =>
    vectorFile(EDIT_HOLD_INPUTS.map((input) => {
      const next = editHoldNow(input.hold as EditHold, input.id, { connection: input.connection, editingId: input.editingId });
      return { input, output: { next, notice: editHoldNotice(next) ?? null } };
    })),
  "follow-up/edit-changed": () =>
    vectorFile(EDIT_CHANGED_INPUTS.map((input) => ({ input, output: queuedEditChanged(input.before, input.after) }))),
};
