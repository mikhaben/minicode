import { expect, test } from "vitest";
import { isEffortSettingId, menuVisibleSettings } from "./modelSettings";

const select = (id: string) => ({ id, kind: "select" as const });

// Defects: OpenCode's agent offered as a model option (the desktop hides it), or another harness's
// setting named `agent` hidden with it.
test("model menus show every setting except OpenCode's agent", () => {
  const settings = [select("variant"), select("agent")];
  expect(menuVisibleSettings({ harness: "opencode", settings }).map(setting => setting.id)).toEqual(["variant"]);
  expect(menuVisibleSettings({ harness: "codex", settings }).map(setting => setting.id)).toEqual(["variant", "agent"]);
  expect(menuVisibleSettings({ harness: "opencode", settings: null })).toEqual([]);
});

// Defect: Codex's service tier or OpenCode's agent read as the reasoning effort.
test("effort is Claude's effort, Codex's reasoningEffort, Pi's thinking or OpenCode's variant", () => {
  expect(["effort", "reasoning", "reasoningEffort", "thinking", "variant"].every(isEffortSettingId)).toBe(true);
  expect(["serviceTier", "agent", "fast", "context"].some(isEffortSettingId)).toBe(false);
});
