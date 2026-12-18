import { describe, expect, it } from "vitest";
import { subagentBrief, subagentModelName, subagentName } from "./subagents";

describe("subagent runs", () => {
  // Defects: a run's model shows its raw id while the catalog names it, an unknown id goes blank,
  // or "inherit" reads as a model.
  it("names a run's model from the catalog, keeps an unknown id and leaves an unspecified one blank", () => {
    const models = [{ id: "claude:haiku-4-5", nativeId: "claude-haiku-4-5", name: "Haiku 4.5" }];
    expect(subagentModelName("claude-haiku-4-5", models)).toBe("Haiku 4.5");
    expect(subagentModelName("claude:haiku-4-5", models)).toBe("Haiku 4.5");
    expect(subagentModelName("custom-model-v2", models)).toBe("custom-model-v2");
    for (const model of [undefined, null, "", " ", "auto", "inherit", "Default"]) expect(subagentModelName(model, models)).toBeUndefined();
  });

  // Defect (owner report 2026-10-23): a Claude run reports the resolved id while the catalog lists
  // the alias (`opus`), so the agents sheet read "claude-opus-5-5".
  it("names a resolved Claude id the catalog lacks by its family and version", () => {
    const models = [{ id: "claude:opus", nativeId: "opus", name: "Opus 5.5" }];
    expect(subagentModelName("claude-opus-5-5", models)).toBe("Opus 5.5");
    expect(subagentModelName("claude-haiku-4-5-20251001", models)).toBe("Haiku 4.5");
    expect(subagentModelName("claude-opus-5-5[1m]", models)).toBe("Opus 5.5");
    expect(subagentModelName("claude-fable-5", models)).toBe("Fable 5");
    expect(subagentModelName("claude-next", models)).toBe("claude-next");
  });

  // Defects: the row keeps the tool's "Task:" prefix or the whole brief.
  it("names a run by its brief's first sentence", () => {
    expect(subagentBrief("Task: Trace ticket refresh paths. Give file and line.")).toBe("Trace ticket refresh paths. Give file and line.");
    expect(subagentName("Task: Trace ticket refresh paths. Give file and line.")).toBe("Trace ticket refresh paths.");
    expect(subagentName("Task")).toBe("Subagent");
  });
});
