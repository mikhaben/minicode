import { expect, it } from "vitest";
import { holdWork, workHoldDeadline, WORK_SETTLE_MS, type RowWork, type WorkHolds } from "./workHold";

const OWNERS_LONGEST_AGENT_PAUSE_MS = 2607;
const working: RowWork = { status: "working", agents: 1 };
const done: RowWork = { status: "unseen", agents: 0 };

function watch() {
  let holds: WorkHolds = new Map();
  return (now: number, work: RowWork, over = false) => {
    const held = holdWork([{ key: "s", work, over }], holds, now);
    holds = held.holds;
    return { work: held.shown[0], due: workHoldDeadline(holds) };
  };
}

it("keeps a session working through the pause before its next turn, and starts over at the next one", () => {
  const see = watch();
  see(0, working);
  for (const ended of [10_000, 20_000]) {
    expect(see(ended, done)).toEqual({ work: working, due: ended + WORK_SETTLE_MS });
    expect(see(ended + OWNERS_LONGEST_AGENT_PAUSE_MS, done).work).toEqual(working);
    expect(see(ended + OWNERS_LONGEST_AGENT_PAUSE_MS, working)).toEqual({ work: working, due: undefined });
  }
});

it("shows the outcome at the deadline, however often the finished session changes meanwhile", () => {
  const see = watch();
  see(0, working);
  see(100, done);
  see(2000, { status: "idle", agents: 0 });
  expect(see(99 + WORK_SETTLE_MS, done).work).toEqual(working);
  expect(see(100 + WORK_SETTLE_MS, done)).toEqual({ work: done, due: undefined });
});

it.each([
  ["needs the user", { status: "needs", agents: 0 }, false],
  ["is held for Undo", { status: "sending", agents: 0 }, false],
  ["was stopped", done, true],
] as const)("shows at once that a session %s, and forgets its work", (_, work, over) => {
  const see = watch();
  see(0, working);
  expect(see(1, work, over)).toEqual({ work, due: undefined });
  expect(see(2, done)).toEqual({ work: done, due: undefined });
});
