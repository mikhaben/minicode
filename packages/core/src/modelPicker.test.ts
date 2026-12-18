import { describe, expect, it } from "vitest";
import {
  coercePickerTab,
  favoritePickerModels,
  matchesModelQuery,
  MODEL_SEARCH_FROM,
  modelPickerView,
  modelProvider,
  openingPickerTab,
  pickerHarnesses,
  pickerList,
  toggledFavorites,
  type PickerModel,
} from "./modelPicker";

const pi = (id: string, name: string, provider?: { id: string; name: string } | null): PickerModel =>
  ({ id: `pi:${id}`, harness: "pi", name, nativeId: id, provider });
const PI: PickerModel[] = [
  pi("openai-codex/gpt-6-astra", "GPT-6 Astra", { id: "openai-codex", name: "OpenAI Codex" }),
  pi("openrouter/aion-3.5", "AionLabs: Aion 3.5", { id: "openrouter", name: "OpenRouter" }),
  pi("openai-codex/gpt-6-luna", "GPT-6 Luna", { id: "openai-codex", name: "OpenAI Codex" }),
  pi("zai/glm-5", "GLM 5", null),
];
const CLAUDE: PickerModel[] = [
  { id: "claude:opus-5", harness: "claude", name: "Claude Opus 5" },
  { id: "claude:sonnet-5", harness: "claude", name: "Claude Sonnet 5" },
];
const OPENCODE: PickerModel[] = [
  { id: "opencode:opencode-go/kimi", harness: "opencode", name: "Kimi K2.6", nativeId: "opencode-go/kimi" },
  { id: "opencode:openai/gpt", harness: "opencode", name: "GPT-5.5", nativeId: "openai/gpt", provider: { id: "openai", name: "OpenAI" } },
];
const ALL = [...PI, ...CLAUDE, ...OPENCODE];
const find = (id: string) => ALL.find((model) => model.id === id);

describe("pickerList", () => {
  it.each([
    // Defect: Pi's models show as one flat list instead of under the providers serving them.
    { tab: "pi" as const, models: PI, groups: [["OpenAI Codex", ["GPT-6 Astra", "GPT-6 Luna"]], ["OpenRouter", ["AionLabs: Aion 3.5"]], ["Z.AI", ["GLM 5"]]] },
    // Defect: OpenCode, which also routes to several providers, stays ungrouped.
    { tab: "opencode" as const, models: OPENCODE, groups: [["OpenCode Go", ["Kimi K2.6"]], ["OpenAI", ["GPT-5.5"]]] },
    // Defect: a single-provider harness grows a pointless group heading.
    { tab: "claude" as const, models: CLAUDE, groups: [[undefined, ["Claude Opus 5", "Claude Sonnet 5"]]] },
    // Defect: Favorites, which mix harnesses, get split by provider or reordered from starring order.
    { tab: "favorites" as const, models: [CLAUDE[1]!, PI[1]!], groups: [[undefined, ["Claude Sonnet 5", "AionLabs: Aion 3.5"]]] },
  ])("groups the $tab tab", ({ tab, models, groups }) => {
    const list = pickerList(tab, models);
    expect(list.groups.map((group) => [group.name, group.models.map((row) => row.model.name)])).toEqual(groups);
  });

  // Defect: arrow keys walk the catalog order while the screen shows the grouped order.
  it("numbers rows in the order the groups show them", () => {
    const list = pickerList("pi", PI);
    expect(list.rows.map((model) => model.name)).toEqual(["GPT-6 Astra", "GPT-6 Luna", "AionLabs: Aion 3.5", "GLM 5"]);
    expect(list.groups.flatMap((group) => group.models.map((row) => list.rows[row.index]))).toEqual(list.rows);
  });

  it.each([
    // Defect: the search ignores the provider, so "codex" can't find OpenAI Codex's models.
    ["codex", ["GPT-6 Astra", "GPT-6 Luna"]],
    ["openrouter", ["AionLabs: Aion 3.5"]],
    ["  LUNA ", ["GPT-6 Luna"]],
    ["nothing", []],
  ])("filters the search %j", (query, names) => {
    const list = pickerList("pi", PI, query);
    expect(list.rows.map((model) => model.name)).toEqual(names);
    if (!names.length) expect(list.groups).toEqual([]);
  });

  it("matches the harness title and the model id", () => {
    expect(matchesModelQuery(CLAUDE[0]!, "claude code")).toBe(true);
    expect(matchesModelQuery(CLAUDE[0]!, "opus-5")).toBe(true);
    expect(matchesModelQuery(CLAUDE[0]!, "pi")).toBe(false);
  });
});

describe("modelProvider", () => {
  // Defect: the id parse overrides the provider the daemon sent (D245).
  it("takes the daemon's provider over the native id", () => {
    expect(modelProvider({ harness: "pi", nativeId: "openrouter/x", provider: { id: "lab", name: "Lab" } })).toEqual({ id: "lab", name: "Lab" });
  });
  it("reads a routed harness's provider from its native id, named as Pi names it", () => {
    expect(modelProvider({ harness: "pi", nativeId: "github-copilot/gpt" })).toEqual({ id: "github-copilot", name: "GitHub Copilot" });
    expect(modelProvider({ harness: "opencode", nativeId: "my-lab/gpt" })).toEqual({ id: "my-lab", name: "My Lab" });
  });
  it("names no provider for a harness that serves its own models or an id without one", () => {
    expect(modelProvider({ harness: "codex", nativeId: "openai/gpt" })).toBeUndefined();
    expect(modelProvider({ harness: "pi", nativeId: "gpt" })).toBeUndefined();
  });
});

describe("tabs", () => {
  // Defect: a CLI hidden on the machine, or not installed, still gets a tab.
  it("shows installed harnesses nobody hides, in the apps' order", () => {
    expect(pickerHarnesses((harness) => harness !== "codex", ["opencode"])).toEqual(["claude", "pi", "antigravity"]);
  });

  it.each([
    // Owner rule: a favorite opens on Favorites.
    [{ id: "pi:openrouter/aion-3.5", harness: "pi" }, ["pi:openrouter/aion-3.5"], "favorites"],
    // Otherwise on its own harness.
    [{ id: "claude:opus-5", harness: "claude" }, ["pi:openrouter/aion-3.5"], "claude"],
    // A harness the picker no longer shows falls back to Favorites.
    [{ id: "codex:gpt", harness: "codex" }, [], "favorites"],
    // Nothing chosen yet opens on the first harness.
    [undefined, [], "claude"],
  ] as const)("opens %j with favorites %j on %s", (current, favorites, tab) => {
    expect(openingPickerTab(current, favorites, ["claude", "opencode", "pi"])).toBe(tab);
  });

  it("keeps a tab only while it shows", () => {
    expect(coercePickerTab("pi", ["claude"])).toBe("favorites");
    expect(coercePickerTab("claude", ["claude"])).toBe("claude");
  });
});

describe("favorites", () => {
  // Defect: a favorite of a hidden harness, or one the catalog dropped, still lists.
  it("lists known favorites of shown harnesses in starring order", () => {
    const ids = ["claude:sonnet-5", "pi:gone", "opencode:openai/gpt", "pi:openrouter/aion-3.5"];
    expect(favoritePickerModels(ids, find, ["claude", "pi"]).map((model) => model.id)).toEqual(["claude:sonnet-5", "pi:openrouter/aion-3.5"]);
  });

  // Defect: starring twice duplicates the entry, or unstarring drops the wrong one.
  it("stars last and unstars in place", () => {
    const starred = toggledFavorites([{ harness: "claude", model: "claude:opus-5" }], CLAUDE[1]!);
    expect(starred).toEqual([{ harness: "claude", model: "claude:opus-5" }, { harness: "claude", model: "claude:sonnet-5" }]);
    expect(toggledFavorites(starred, CLAUDE[0]!)).toEqual([{ harness: "claude", model: "claude:sonnet-5" }]);
  });
});

// Owner rule 2026-10-29, shared by every app's picker. Defects: search one model late or early, a query applied to a tab
// without a search field, a favorite current model opening on its harness, or a hidden tab kept after the machine hides it.
describe("modelPickerView", () => {
  const many = (count: number): PickerModel[] => Array.from({ length: count }, (_, index) => ({ id: `pi:m${index}`, harness: "pi", name: `Model ${index}` }));
  it("searches a tab of the threshold's models, opens on Favorites for a favorite and falls back from a hidden tab", () => {
    const at = modelPickerView({ query: " model 1 ", models: { pi: many(MODEL_SEARCH_FROM) }, harnesses: ["pi"], favorites: [], current: { id: "pi:m0", harness: "pi" } });
    expect([at.shown, at.searchable, at.needle, at.rows.length]).toEqual(["pi", true, "model 1", 6]);
    const under = modelPickerView({ query: "model 1", models: { pi: many(MODEL_SEARCH_FROM - 1) }, harnesses: ["pi"], favorites: [], current: { id: "pi:m0", harness: "pi" } });
    expect([under.searchable, under.rows.length]).toEqual([false, MODEL_SEARCH_FROM - 1]);
    expect(modelPickerView({ query: "", models: { pi: many(2) }, harnesses: ["pi"], favorites: ["pi:m1"], current: { id: "pi:m1", harness: "pi" } }).shown).toBe("favorites");
    expect(modelPickerView({ tab: "codex", query: "", models: { pi: many(2) }, harnesses: ["pi"], favorites: [] }).shown).toBe("favorites");
  });
});
