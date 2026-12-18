import { describe, expect, it } from "vitest";
import { runningTurnStart, type RunningTurnBlock } from "./runningTurn";

const user = (state?: string): RunningTurnBlock => ({ role: "user", ...(state ? { turn: { state } } : {}) });
const reply: RunningTurnBlock = { role: "assistant" };

// Defects each case catches: a stale request from an older turn pins under the running one; a steer
// is taken for a new turn and hides the running turn's requests; a busy session's turn without a
// recorded state never counts as running.
describe("runningTurnStart", () => {
  it("is the last turn's message while that turn is submitted or running", () => {
    expect(runningTurnStart([user("interrupted"), reply, user("running"), reply], false)).toBe(2);
    expect(runningTurnStart([user("settled"), reply, user("submitted")], false)).toBe(2);
  });
  it("is none once the last turn ended, whatever an older turn left", () => {
    for (const state of ["settled", "failed", "stopped", "interrupted"]) expect(runningTurnStart([user("running"), reply, user(state), reply], true)).toBe(-1);
  });
  it("keeps a steer in the turn it steered", () => {
    expect(runningTurnStart([user("settled"), user("running"), reply, user(), reply], false)).toBe(1);
  });
  it("counts a message without a recorded turn, or no message, as running while the session is busy", () => {
    expect(runningTurnStart([user(), reply], true)).toBe(0);
    expect(runningTurnStart([user(), reply], false)).toBe(-1);
    expect(runningTurnStart([reply], true)).toBe(0);
    expect(runningTurnStart([{ role: "user", draft: true }, reply], true)).toBe(0);
  });
});
