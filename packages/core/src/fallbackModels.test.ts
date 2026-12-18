import { describe, expect, it } from "vitest";
import { addFallback, applyFallbackAction, canAddFallback, fallbackActionOf, fallbackActions, FALLBACK_MODELS_MAX, fallbackLimitText, moveFallback, nextFallbackCandidate, pickedFallback, removeFallback, replaceFallback } from "./fallbackModels";

const entry = (harness: string, model: string) => ({ harness, model });
const gpt = entry("codex", "codex:gpt-6-1");
const haiku = entry("claude", "claude:haiku-5-5");
const sonnet = entry("claude", "claude:sonnet-5-5");

describe("fallback models", () => {
  // Backend D401. Defects: the editor sends a sixth entry the daemon refuses, or a full list disables Add without saying why.
  it("stops at the daemon's limit and says so", () => {
    const full = Array.from({ length: FALLBACK_MODELS_MAX }, (_, index) => entry("pi", `pi:m${index}`));
    expect(canAddFallback(full)).toBe(false);
    expect(addFallback(full, gpt)).toEqual(full);
    expect(fallbackLimitText(full)).toBe("Up to 5 fallback models");
    expect(fallbackLimitText([gpt])).toBeUndefined();
  });

  // Backend D395 walks the list without repeats. Defect: a duplicate entry the walk would skip anyway takes a slot.
  it("keeps each model once", () => {
    expect(addFallback([gpt], gpt)).toEqual([gpt]);
    expect(addFallback([gpt], haiku)).toEqual([gpt, haiku]);
    expect(replaceFallback([gpt, haiku], 1, gpt)).toEqual([gpt, haiku]);
    expect(replaceFallback([gpt, haiku], 1, sonnet)).toEqual([gpt, sonnet]);
  });

  // Defect: Add proposes the model new chats already use, or one already in the list.
  it("proposes the first model neither listed nor the primary", () => {
    expect(nextFallbackCandidate([gpt], [sonnet, gpt, haiku], sonnet)).toEqual(haiku);
    expect(nextFallbackCandidate([gpt, haiku], [gpt, haiku])).toBeUndefined();
  });

  // Defects: moving past an end drops or duplicates an entry, or removal takes the wrong one.
  it("reorders and removes in place", () => {
    expect(moveFallback([gpt, haiku, sonnet], 2, -1)).toEqual([gpt, sonnet, haiku]);
    expect(moveFallback([gpt, haiku], 0, -1)).toEqual([gpt, haiku]);
    expect(moveFallback([gpt, haiku], 1, 1)).toEqual([gpt, haiku]);
    expect(removeFallback([gpt, haiku, sonnet], 1)).toEqual([gpt, sonnet]);
  });

  // Defects: a menu offers a move off either end, a dialog's label maps to the wrong action, or a pick on another harness keeps settings it doesn't take.
  it("offers each entry's actions and applies them", () => {
    expect(fallbackActions(0, 2)).toEqual(["change", "down", "remove"]);
    expect(fallbackActions(1, 2)).toEqual(["change", "up", "remove"]);
    expect(fallbackActions(0, 1)).toEqual(["change", "remove"]);
    expect(fallbackActionOf("Move up")).toBe("up");
    expect(fallbackActionOf(undefined)).toBeUndefined();
    expect(applyFallbackAction([gpt, haiku], 1, "up")).toEqual([haiku, gpt]);
    expect(applyFallbackAction([gpt, haiku], 0, "remove")).toEqual([haiku]);
    const tuned = { ...sonnet, modelSettings: { effort: "high" } };
    expect(pickedFallback({ harness: "claude", id: "claude:haiku-5-5" }, tuned)).toEqual({ ...haiku, modelSettings: { effort: "high" } });
    expect(pickedFallback({ harness: "codex", id: "codex:gpt-6-1" }, tuned)).toEqual(gpt);
  });
});
