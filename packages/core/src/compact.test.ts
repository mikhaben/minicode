import { describe, expect, it } from "vitest";
import type { CompactionOrigin } from "@minicode/protocol";
import { compactionHasMessage, compactionLine, isAutomaticCompactionFailure, isAutomaticCompactionRun, isCompactCommand, isCompactionTurn } from "./compact";

describe("compact command", () => {
  it("matches a standalone /compact command", () => {
    expect(isCompactCommand("/compact")).toBe(true);
    expect(isCompactCommand("  /COMPACT\n")).toBe(true);
  });

  it("does not consume ordinary prompt text", () => {
    expect(isCompactCommand("/compact now")).toBe(false);
    expect(isCompactCommand("mention /compact in docs")).toBe(false);
    expect(isCompactCommand("/compacted")).toBe(false);
  });
});

// Defects: unmarked `/compact` text or a draft reads as a compaction, a compaction loses its
// extra input, or one that is running, failed, stopped or unconfirmed reads as finished.
describe("compaction turn", () => {
  it("is a sent block the daemon marked, never text alone", () => {
    expect(isCompactionTurn({ compaction: { origin: "user" } })).toBe(true);
    expect(isCompactionTurn({ compaction: { origin: "unknown" } })).toBe(true);
    expect(isCompactionTurn({ compaction: { origin: "user" }, draft: true })).toBe(false);
    expect(isCompactionTurn({ compaction: null })).toBe(false);
    expect(isCompactionTurn({})).toBe(false);
  });

  it("keeps a message only when it carries more than the command", () => {
    expect(compactionHasMessage({ text: "/compact", attachments: [] })).toBe(false);
    expect(compactionHasMessage({ text: "/compact keep the API notes" })).toBe(true);
    expect(compactionHasMessage({ text: "/compact", attachments: [{}] })).toBe(true);
  });

  it("shows the outcome once the compaction ends", () => {
    const line = (origin: "user" | "automatic" | "unknown", state?: "submitted" | "running" | "settled" | "failed" | "stopped" | "interrupted" | "unknown" | "idle", live = false) =>
      compactionLine({ text: "/compact", compaction: { origin }, ...(state ? { turn: { state } } : {}) }, live);
    expect(line("automatic", "settled")).toBe("Conversation compacted");
    expect(line("user", "settled")).toBe("Conversation compacted");
    expect(line("unknown", "settled")).toBe("Conversation compacted");
    expect(line("automatic", "running")).toBeUndefined();
    expect(line("user", "submitted")).toBeUndefined();
    expect(line("automatic", "failed")).toBe("Compaction failed");
    expect(line("automatic", "stopped")).toBe("Compaction stopped");
    expect(line("user", "interrupted")).toBe("Compaction stopped");
    expect(line("automatic", "unknown")).toBe("Compaction not confirmed");
    expect(line("automatic", "idle")).toBe("Compaction not confirmed");
    expect(line("automatic")).toBe("Compaction not confirmed");
    expect(line("user", undefined, true)).toBeUndefined();
  });

  it("is an automatic failure only when the daemon started it and it failed", () => {
    const failed = { state: "failed" as const };
    expect(isAutomaticCompactionFailure({ compaction: { origin: "automatic" }, turn: failed })).toBe(true);
    expect(isAutomaticCompactionFailure({ compaction: { origin: "automatic" }, turn: { state: "settled" } })).toBe(false);
    expect(isAutomaticCompactionFailure({ compaction: { origin: "user" }, turn: failed })).toBe(false);
    expect(isAutomaticCompactionFailure({ compaction: { origin: "unknown" }, turn: failed })).toBe(false);
    expect(isAutomaticCompactionFailure({ turn: failed })).toBe(false);
  });
});

// The daemon keeps its automatic compaction of an idle conversation out of session lists. Defects: a
// user's /compact, a real turn, an earlier run or an unknown origin reads as automatic.
describe("automatic compaction run", () => {
  const block = (runId: string, origin?: CompactionOrigin) => ({
    role: "user",
    text: "/compact",
    ...(origin ? { compaction: { origin } } : {}),
    turn: { runId, state: "running" as const },
  });

  it("is the current run under a block the daemon marked automatic", () => {
    expect(isAutomaticCompactionRun([block("r1", "automatic")], "r1")).toBe(true);
    expect(isAutomaticCompactionRun([block("r1", "automatic"), block("r2")], "r2")).toBe(false);
    expect(isAutomaticCompactionRun([block("r1", "user")], "r1")).toBe(false);
    expect(isAutomaticCompactionRun([block("r1", "unknown")], "r1")).toBe(false);
    expect(isAutomaticCompactionRun([block("r1")], "r1")).toBe(false);
    expect(isAutomaticCompactionRun([block("r1", "automatic")], undefined)).toBe(false);
  });
});
