import type { HostModelCatalog } from "@minicode/protocol";

export function modelCatalog(): HostModelCatalog {
  return { errors: {}, models: {
    claude: [{ id: "claude:opus-5-5", harness: "claude", name: "Claude Opus 5.5", nativeId: "claude-opus-5-5", contextWindow: 200000, settings: [{ id: "effort", label: "Reasoning", kind: "select", value: "high", options: [{ value: "low", label: "Low" }, { value: "high", label: "High" }] }] }],
    codex: [{ id: "codex:gpt-5.4", harness: "codex", name: "GPT-5.4", nativeId: "gpt-5.4" }],
    opencode: [{ id: "opencode:glm-5", harness: "opencode", name: "GLM 5", nativeId: "glm-5", provider: { id: "opencode", name: "OpenCode" } }],
    pi: [{ id: "pi:default", harness: "pi", name: "Default", provider: { id: "openai-codex", name: "OpenAI Codex" } }],
    antigravity: [{ id: "antigravity:gemini-3.5-pro", harness: "antigravity", name: "Gemini 3.5 Pro", nativeId: "gemini-3.5-pro", settings: [{ id: "effort", label: "Thinking", kind: "select", value: "medium", options: [{ value: "low", label: "Low" }, { value: "medium", label: "Medium" }, { value: "high", label: "High" }] }] }],
  } };
}
