import { describe, expect, it } from "vitest";
import type { Block, Session } from "@minicode/protocol";
import { canEditLastTurn, lastUserTurnStartIndex, type TurnBlock } from "./editLastTurn";

const turn: TurnBlock[] = [
  { role: "user" },
  { role: "assistant" },
];

describe("editLastTurn", () => {
  it("finds the latest user turn and skips drafts", () => {
    expect(lastUserTurnStartIndex([{ role: "user" }, { role: "assistant" }, { role: "user" }, { role: "assistant" }])).toBe(2);
    expect(lastUserTurnStartIndex([{ role: "user" }, { role: "assistant" }, { role: "user", draft: true }])).toBe(0);
    expect(canEditLastTurn({ harness: "pi" }, [...turn, { role: "user", draft: true }])).toBe(true);
  });

  it("allows edit on idle pi and OpenCode sessions", () => {
    expect(canEditLastTurn({ harness: "pi" }, turn)).toBe(true);
    expect(canEditLastTurn({ harness: "opencode" }, turn)).toBe(true);
  });

  it("blocks edit while busy, asking, queued, or on unsupported harnesses", () => {
    expect(canEditLastTurn({ harness: "pi", busy: true }, turn)).toBe(false);
    expect(canEditLastTurn({ harness: "pi", pendingQuestion: {} }, turn)).toBe(false);
    expect(canEditLastTurn({ harness: "pi", queuedMessages: [{}] }, turn)).toBe(false);
    expect(canEditLastTurn({ harness: "pi", editingQueuedMessageId: "q1" }, turn)).toBe(false);
    expect(canEditLastTurn({ harness: "claude" }, turn)).toBe(false);
    expect(canEditLastTurn({ harness: "pi" }, [])).toBe(false);
  });

  it("needs a Codex turn id and refuses a note card turn", () => {
    expect(canEditLastTurn({ harness: "codex" }, turn)).toBe(false);
    expect(canEditLastTurn({ harness: "codex" }, [{ role: "user", providerTurnId: "t1" }])).toBe(true);
    expect(canEditLastTurn({ harness: "pi" }, [{ role: "user", noteCard: {} }])).toBe(false);
  });

  // Backend W16: the daemon refuses `wake_not_editable`. Defect: Edit offered on a turn nobody typed.
  it("refuses a wake turn", () => {
    expect(canEditLastTurn({ harness: "pi" }, [...turn, { role: "user", wake: { reason: "background" } }, { role: "assistant" }])).toBe(false);
  });

  // Defect: Edit offered on a compaction, whose bubble no longer shows, or on an earlier prompt
  // past it; or unmarked `/compact` text losing its edit.
  it("refuses a compaction turn, not unmarked /compact text", () => {
    const compaction = { role: "user", text: "/compact", compaction: { origin: "user" as const } };
    expect(canEditLastTurn({ harness: "pi" }, [...turn, compaction, { role: "system" }])).toBe(false);
    expect(canEditLastTurn({ harness: "pi" }, [...turn, { ...compaction, compaction: null }])).toBe(true);
  });

  it("accepts a protocol session and its blocks", () => {
    const session = { harness: "pi", queuedMessages: [] } as Pick<Session, "harness" | "queuedMessages">;
    const blocks: Block[] = [{ id: "u1", role: "user", text: "hello" }, { id: "x", role: "future" }];
    expect(canEditLastTurn(session, blocks)).toBe(true);
  });

  it("refuses edit while a handoff is pending", () => {
    const handoff = { from: "pi", model: "pi:sonnet", reason: "fresh" };
    expect(canEditLastTurn({ harness: "pi", handoff }, turn)).toBe(false);
    expect(canEditLastTurn({ harness: "codex", handoff }, [{ role: "user", providerTurnId: "t1" }])).toBe(false);
    expect(canEditLastTurn({ harness: "pi", handoff: null }, turn)).toBe(true);
  });
});
