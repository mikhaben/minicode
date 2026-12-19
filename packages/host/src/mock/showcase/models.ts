import type { AgentModel, HostModelCatalog } from "@minicode/protocol";

const effort = (value: string, names: readonly string[]): AgentModel["settings"] => [{
  id: "effort", label: "Reasoning", kind: "select", value,
  options: names.map((name) => ({ value: name, label: name === "xhigh" ? "Extra high" : name[0]!.toUpperCase() + name.slice(1) })),
}];
const CLAUDE = ["low", "medium", "high", "xhigh", "max"];
const CODEX = ["low", "medium", "high", "xhigh"];

export const SHOWCASE_MODELS: HostModelCatalog = { errors: {}, models: {
  claude: [
    { id: "claude:opus-5-5", harness: "claude", name: "Claude Opus 5.5", nativeId: "claude-opus-5-5", contextWindow: 1_000_000, settings: effort("high", CLAUDE) },
    { id: "claude:fable-5-2", harness: "claude", name: "Claude Fable 5.2", nativeId: "claude-fable-5-2", contextWindow: 1_000_000, settings: effort("high", CLAUDE) },
    { id: "claude:sonnet-5-5", harness: "claude", name: "Claude Sonnet 5.5", nativeId: "claude-sonnet-5-5", contextWindow: 1_000_000, settings: effort("medium", CLAUDE) },
    { id: "claude:haiku-5-5", harness: "claude", name: "Claude Haiku 5.5", nativeId: "claude-haiku-5-5", contextWindow: 200_000 },
  ],
  codex: [
    { id: "codex:gpt-6-astra", harness: "codex", name: "GPT-6 Astra", nativeId: "gpt-6-astra", contextWindow: 400_000, settings: effort("high", CODEX) },
    { id: "codex:gpt-6-luna", harness: "codex", name: "GPT-6 Luna", nativeId: "gpt-6-luna", contextWindow: 400_000, settings: effort("medium", CODEX) },
  ],
  antigravity: [{ id: "antigravity:gemini-4-argon", harness: "antigravity", name: "Gemini 4 Argon", nativeId: "gemini-4-argon", contextWindow: 1_000_000, settings: effort("medium", ["low", "medium", "high"]) }],
  opencode: [{ id: "opencode:glm-5", harness: "opencode", name: "GLM 5", nativeId: "glm-5", contextWindow: 200_000, provider: { id: "opencode", name: "OpenCode" } }],
  pi: [{ id: "pi:default", harness: "pi", name: "Default", provider: { id: "openai-codex", name: "OpenAI Codex" } }],
} };

const SHARE: readonly [string, number][] = [
  ["claude:opus-5-5", 6], ["claude:fable-5-2", 3], ["claude:sonnet-5-5", 3], ["codex:gpt-6-astra", 4], ["codex:gpt-6-luna", 2], ["antigravity:gemini-4-argon", 2], ["opencode:glm-5", 1],
];
const ALL = Object.values(SHOWCASE_MODELS.models).flat();
export const SESSION_MODELS: readonly AgentModel[] = SHARE.flatMap(([id, share]) => {
  const model = ALL.find((item) => item.id === id);
  if (!model) throw new Error(`the showcase catalog has no model ${id}`);
  return Array.from({ length: share }, () => model);
});
