import { expect, it } from "vitest";
import { escapeStopDecision } from "./escapeStop";

it("stops only on a second Escape for the same turn inside the window", () => {
  const turn = { sessionId: "a", runId: "r1" };
  expect(escapeStopDecision(undefined, turn, 0)).toBe("arm");
  const armed = { ...turn, until: 1000 };
  expect(escapeStopDecision(armed, turn, 999)).toBe("stop");
  expect(escapeStopDecision(armed, turn, 1000)).toBe("arm");
  expect(escapeStopDecision(armed, { sessionId: "b", runId: "r1" }, 500)).toBe("arm");
  expect(escapeStopDecision(armed, { sessionId: "a", runId: "r2" }, 500)).toBe("arm");
  // A turn the daemon names after the first press is still the same turn.
  expect(escapeStopDecision({ sessionId: "a", until: 1000 }, turn, 500)).toBe("stop");
});
