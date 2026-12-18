import type { AgentModel, HostModelCatalog, Settings } from "@minicode/protocol";
import { agentOptions, effortChoice, effortSetting, homeAgent, sideChatAgent } from "./agentOptions";

const effort = { id: "effort", kind: "select" as const, label: "Effort", value: "medium", options: [{ label: "Low", value: "low" }, { label: "Medium", value: "medium" }, { label: "High", value: "high" }] };
const model = (harness: string, id: string, settings?: AgentModel["settings"]): AgentModel => ({ harness, id, name: id, ...(settings ? { settings } : {}) });
const catalog: HostModelCatalog = {
  models: { claude: [model("claude", "claude:opus", [effort])], codex: [model("codex", "codex:gpt"), model("codex", "codex:mini")], opencode: [], pi: [model("pi", "pi:x")] },
  errors: { pi: "Pi could not read its models" },
};

// Cases from the machine's new-chat rule (root D13, D251) as Engine and onboarding offer it.
it.each<[string, Settings, { harnesses: string[]; choice: unknown }]>([
  ["installed, unhidden CLIs in the apps' order; a CLI with no models or a catalog error is left out", {},
    { harnesses: ["claude", "codex"], choice: { harness: "claude", model: "claude:opus", modelSettings: { effort: "medium" }, runtimeMode: "supervised" } }],
  ["a hidden CLI is not offered and the choice falls past it", { "models.pickerHidden": ["claude"] },
    { harnesses: ["codex"], choice: { harness: "codex", model: "codex:gpt", modelSettings: {}, runtimeMode: "supervised" } }],
  ["the machine's defaults pick the harness, model, effort and access", { "models.defaults": { defaultHarness: "codex", defaultModels: { codex: "codex:mini" }, runtimeMode: "auto" } },
    { harnesses: ["claude", "codex"], choice: { harness: "codex", model: "codex:mini", modelSettings: {}, runtimeMode: "auto" } }],
  ["the last used choice applies when the machine sets no default", { "models.lastUsed": { harness: "claude", model: "claude:opus", settingsByHarness: { claude: { effort: "high" } }, runtimeMode: "full-access" } },
    { harnesses: ["claude", "codex"], choice: { harness: "claude", model: "claude:opus", modelSettings: { effort: "high" }, runtimeMode: "full-access" } }],
  ["nothing usable leaves no choice", { "models.pickerHidden": ["claude", "codex"] }, { harnesses: [], choice: null }],
])("%s", (_name, settings, expected) => {
  const { kind, catalog: read, favorites, fallbacks, harnesses, choice } = agentOptions(settings, catalog);
  expect({ kind, catalog: read, favorites, fallbacks, harnesses, choice }).toEqual({ kind: "ready", catalog, favorites: [], fallbacks: [], ...expected });
});

// Backend model-fallback plan D400. Defect: Engine's Backup models shows an empty list on a machine that has one.
it("reads the machine's backup models", () => {
  const fallbacks = [{ harness: "codex", model: "codex:gpt" }];
  expect(agentOptions({ "models.fallbacks": fallbacks }, catalog).fallbacks).toEqual(fallbacks);
});

// D-ENGINE: a harness switch lands on the machine's choice there or the harness's first model; a model change keeps what the new model offers.
it.each<[string, Parameters<typeof homeAgent>[1], string | undefined, Record<string, string> | undefined, unknown]>([
  ["switching to the choice's harness takes its model and settings", "claude", undefined, undefined, { harness: "claude", model: "claude:opus", modelSettings: { effort: "high" } }],
  ["switching to another harness takes its first model with its defaults", "codex", undefined, undefined, { harness: "codex", model: "codex:gpt", modelSettings: {} }],
  ["a model change keeps an offered effort", "claude", "claude:opus", { effort: "low" }, { harness: "claude", model: "claude:opus", modelSettings: { effort: "low" } }],
  ["a model change drops a value the model doesn't offer", "claude", "claude:opus", { effort: "max", fast: "on" }, { harness: "claude", model: "claude:opus", modelSettings: { effort: "medium" } }],
  ["a model the catalog doesn't list changes nothing", "codex", "codex:gone", {}, undefined],
])("%s", (_name, harness, modelId, kept, expected) => {
  const options = agentOptions({ "models.lastUsed": { harness: "claude", model: "claude:opus", settingsByHarness: { claude: { effort: "high" } } } }, catalog);
  expect(homeAgent(options, harness, modelId, kept)).toEqual(expected);
});
it("keeps Codex effort identifiers separate from the labels shown for live and saved picks", () => {
  const astra = model("codex", "codex:gpt-6.3-astra", [{ ...effort, id: "reasoningEffort", options: [
    { value: "persistent", label: "persistent" }, { value: "custom", label: "provider name" },
  ] }]);
  const setting = effortSetting(astra)!;
  const menu = effortChoice(setting, { reasoningEffort: "persistent" });
  expect(menu.shown).toBe("Persistent");
  expect(menu.labels).toEqual(["Persistent", "provider name"]);
  expect(menu.valueOf("Persistent")).toBe("persistent");
  expect(effortChoice(setting, { reasoningEffort: "ultra" }).shown).toBe("Ultra");
});

it("finds a model's effort select and nothing on a model without one", () => {
  expect(effortSetting(catalog.models.claude[0])).toEqual(effort);
  expect(effortSetting(catalog.models.codex[0])).toBeUndefined();
});
// Defect: a stored favorite list never reaches the pickers, so the composer menu shows only the current model.
it("carries the machine's starred models in starring order", () => {
  const favorites = [{ harness: "codex", model: "codex:mini" }, { harness: "claude", model: "claude:opus" }];
  expect(agentOptions({ "models.favorites": favorites }, catalog).favorites).toEqual(favorites);
});
// Backend D358. Defect: a new side chat ignores the profile's side chat agent, or keeps the home's settings with another model.
it("starts a side chat with the profile's agent, else the home session's", () => {
  const home = { harness: "claude", model: "claude:opus", modelSettings: { effort: "high" } };
  expect(sideChatAgent({}, home)).toEqual(home);
  expect(sideChatAgent(undefined, { harness: "codex", model: "codex:gpt", modelSettings: null })).toEqual({ harness: "codex", model: "codex:gpt", modelSettings: {} });
  expect(sideChatAgent({ sideChatAgent: { harness: "codex", model: "codex:mini" } }, home)).toEqual({ harness: "codex", model: "codex:mini", modelSettings: {} });
});
