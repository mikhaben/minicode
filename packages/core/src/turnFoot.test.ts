import { expect, it } from "vitest";
import type { AgentTurnView } from "./sessionTurns";
import { formatClock } from "./time";
import { turnFoot } from "./turnFoot";

const settled: AgentTurnView = { kind: "agent", id: "agent:u1", state: "done", harness: "claude", model: "claude:opus", parts: [], streaming: false, copyText: "The answer.", startedAt: 1_000, durationMs: 42_000, blocks: [] };

it("puts how long a settled reply worked and the clock time it finished under it", () => {
  expect(turnFoot(settled, "24h")).toEqual({ worked: "Worked for 42s", finished: formatClock(43_000, "24h") });
  expect(turnFoot({ ...settled, copyText: "" }, "12h")).toEqual({ worked: "Worked for 42s", finished: formatClock(43_000, "12h") });
  expect(turnFoot({ ...settled, startedAt: undefined }, "24h")).toEqual({ worked: "Worked for 42s" });
});

it("gives no footer to a running reply, a segment before a steer, an unrecorded duration, a message stopped before sending or a compaction without text", () => {
  expect(turnFoot({ ...settled, state: "running" }, "24h")).toBeUndefined();
  expect(turnFoot({ ...settled, continues: true }, "24h")).toBeUndefined();
  expect(turnFoot({ ...settled, durationMs: undefined }, "24h")).toBeUndefined();
  expect(turnFoot({ ...settled, state: "stopped", user: { id: "u1", role: "user", text: "Hi", turn: { runId: "r1", state: "stopped" } } }, "24h")).toBeUndefined();
  expect(turnFoot({ ...settled, compact: true, copyText: "" }, "24h")).toBeUndefined();
  expect(turnFoot({ ...settled, compact: true }, "24h")).toBeDefined();
});
