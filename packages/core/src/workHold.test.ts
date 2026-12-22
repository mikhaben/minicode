import { expect, it } from "vitest";
import type { SessionRowStatus } from "./sessionList";
import { holdWork, keepsWorkingPlace, workHoldDeadline, WORK_SETTLE_MS, type WorkHolds } from "./workHold";

const OWNERS_LONGEST_AGENT_PAUSE_MS = 2607;

function watch() {
  let holds: WorkHolds = new Map();
  return (now: number, status: SessionRowStatus, over = false) => {
    holds = holdWork([{ key: "s", status, over }], holds, now);
    return { held: keepsWorkingPlace(holds, "s"), due: workHoldDeadline(holds) };
  };
}

it("holds a session's place through the pause before its next turn, and starts over at the next one", () => {
  const see = watch();
  see(0, "working");
  for (const ended of [10_000, 20_000]) {
    const due = ended + WORK_SETTLE_MS;
    expect(see(ended, "unseen")).toEqual({ held: true, due });
    expect(see(ended + OWNERS_LONGEST_AGENT_PAUSE_MS, "unseen")).toEqual({ held: true, due });
    expect(see(ended + OWNERS_LONGEST_AGENT_PAUSE_MS, "working")).toEqual({ held: false, due: undefined });
  }
});

it("releases the place at the deadline, however often the finished session changes meanwhile", () => {
  const see = watch();
  see(0, "working");
  see(100, "unseen");
  see(2000, "idle");
  expect(see(99 + WORK_SETTLE_MS, "unseen").held).toBe(true);
  expect(see(100 + WORK_SETTLE_MS, "unseen")).toEqual({ held: false, due: undefined });
});

it.each([
  ["needs the user", "needs", false],
  ["is held for Undo", "sending", false],
  ["was stopped", "unseen", true],
] as const)("releases at once a session that %s, and forgets its work", (_, status, over) => {
  const see = watch();
  see(0, "working");
  expect(see(1, status, over)).toEqual({ held: false, due: undefined });
  expect(see(2, "unseen")).toEqual({ held: false, due: undefined });
});
