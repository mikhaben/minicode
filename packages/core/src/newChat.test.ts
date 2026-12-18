import { describe, expect, it } from "vitest";
import reuseVectors from "./newChat.reuse-vectors.json";
import type { ModelDefaults } from "@minicode/protocol";
import { fixedNewChatDefaults, newChatAccess, projectModelSettings, reuseLastUsedDefaults, reusesLastUsed } from "./newChat";
import { newModelSelection, resolveModelAvailability } from "./modelAvailability";

const effort = (value: string) => ({ id: "effort", value, options: [{ value: "low" }, { value: "high" }, { value: "max" }] });

it("new-chat reuse requires every default source to be empty", () => {
  for (const { defaults, reuse } of reuseVectors) {
    expect(reusesLastUsed(defaults as ModelDefaults), JSON.stringify(defaults)).toBe(reuse);
  }
});
it("projects only supplied settings, keeping offered values or their defaults without mutating inputs", () => {
  const settings = Object.freeze([Object.freeze(effort("high"))]);
  const values = Object.freeze({ effort: "low", unrelated: "true" });
  expect(projectModelSettings(settings, values)).toEqual({ effort: "low" });
  expect(projectModelSettings(settings, { effort: "retired" })).toEqual({ effort: "high" });
  expect(projectModelSettings(settings)).toEqual({ effort: "high" });
  expect(projectModelSettings([], values)).toEqual({});
  expect(values).toEqual({ effort: "low", unrelated: "true" });
});

describe("reuse last used (D251)", () => {
  // Defect: the toggle reads "reuse" while a stored default still decides new chats.
  it.each([
    [{ defaultModels: {}, defaultModelSettings: {} }, true],
    [{}, true],
    [{ defaultHarness: "claude", defaultModels: {}, defaultModelSettings: {} }, false],
    [{ defaultModels: { codex: "codex:gpt" }, defaultModelSettings: {} }, false],
    [{ defaultModels: {}, defaultModelSettings: { claude: { effort: "max" } } }, false],
    [{ defaultModels: {}, defaultModelSettings: {}, runtimeMode: "auto" as const }, false],
  ])("%j reuses: %s", (defaults, reuses) => {
    expect(reusesLastUsed(defaults)).toBe(reuses);
  });

  // Defect: a fixed choice still loses to the last used one, or carries another harness's model.
  it("a fixed choice decides new chats over the last used one", () => {
    const fixed = fixedNewChatDefaults({ harness: "codex", model: "codex:mini", modelSettings: {} }, "full-access");
    const selection = newModelSelection(fixed, { harness: "claude", model: "claude:opus" });
    const catalog = { models: { codex: [{ harness: "codex", id: "codex:mini", name: "Mini" }] }, errors: {} };
    expect(resolveModelAvailability({ selection, catalog }).selection).toEqual({ kind: "chosen", source: "preferred", effective: { harness: "codex", model: "codex:mini", modelSettings: {}, runtimeMode: "full-access" } });
    expect(newChatAccess(fixed, { settingsByHarness: {}, runtimeMode: "auto" })).toBe("full-access");
  });

  // Defect: reusing ignores the last access picked, or an unknown stored mode leaks into a chat.
  it("reusing takes the last used access, and Supervised without a known one", () => {
    expect(newChatAccess(reuseLastUsedDefaults(), { settingsByHarness: {}, runtimeMode: "auto" })).toBe("auto");
    expect(newChatAccess({ runtimeMode: "unknown" }, { settingsByHarness: {} })).toBe("supervised");
  });
});
