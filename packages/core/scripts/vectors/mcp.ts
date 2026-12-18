import type { McpHealthState } from "@minicode/protocol";
import { mcpContextText, mcpPickerServers, mcpTagParts, newMcpTag, taggedMcpServers, type McpServerRef, type McpTag } from "../../src/mcp";

const vectorFile = (cases: { input: unknown; output: unknown }[]) => `${JSON.stringify(cases, null, 2)}\n`;

const server = (provider: string, name: string, scope = "user", configPath = `/home/u/.${provider}.json`): McpServerRef => ({ provider, name, scope, configPath });
const GITHUB = server("claude", "github");
const GITHUB_CODEX = server("codex", "github", "user", "/home/u/.codex/config.toml");
const GITHUB_PROJECT = server("claude", "github", "project", "/work/.mcp.json");
const LINEAR = server("claude", "linear");

const NEW_TAG_INPUTS: { server: McpServerRef; existing: McpTag[] }[] = [
  { server: GITHUB, existing: [] },
  { server: GITHUB_CODEX, existing: [{ server: GITHUB, token: "@mcp/github" }] },
  { server: GITHUB_PROJECT, existing: [{ server: GITHUB, token: "@mcp/github" }, { server: GITHUB_CODEX, token: "@mcp/claude/github" }] },
  {
    server: GITHUB_PROJECT,
    existing: [
      { server: GITHUB, token: "@mcp/github" },
      { server: GITHUB_CODEX, token: "@mcp/claude/github" },
      { server: LINEAR, token: "@mcp/claude/project/github" },
      { server: LINEAR, token: "@mcp/claude/project/github-2" },
    ],
  },
];

const TAGS: McpTag[] = [
  { server: GITHUB, token: "@mcp/github" },
  { server: GITHUB_CODEX, token: "@mcp/codex/github" },
  { server: LINEAR, token: "@mcp/linear" },
];

const PARTS_INPUTS = [
  { text: "", tags: TAGS },
  { text: "use @mcp/github", tags: [] },
  { text: "use @mcp/github now", tags: TAGS },
  { text: "@mcp/github.", tags: TAGS },
  { text: "x@mcp/github @mcp/githubby (@mcp/linear)", tags: TAGS },
  { text: "@mcp/codex/github and @mcp/github", tags: TAGS },
  { text: "😀 @mcp/linear, then é @mcp/github", tags: TAGS },
  { text: "[@mcp/linear]", tags: TAGS },
];

const CONTEXT_INPUTS = [
  { servers: [], text: "ship it" },
  { servers: [GITHUB], text: "ship it" },
  { servers: [GITHUB, server("opencode", "say \"hi\"")], text: "" },
];

const health = (state: McpHealthState) => state;
const PICKER_CONNECTIONS = [
  { ...server("claude", "zeta"), enabled: true },
  { ...server("claude", "alpha"), enabled: true },
  { ...server("claude", "beta"), enabled: false },
  { ...server("claude", "gamma"), enabled: true },
  { ...server("claude", "delta"), enabled: true },
  { ...server("codex", "alpha", "user", "/home/u/.codex/config.toml"), enabled: true },
  { ...server("claude", "Linear", "local", ""), enabled: true },
];
const PICKER_HEALTH: [string, McpHealthState][] = [
  ["gamma", health("needsAuth")],
  ["delta", health("failed")],
  ["zeta", health("connected")],
];
const PICKER_INPUTS = [
  { harness: "claude", query: "" },
  { harness: "codex", query: "" },
  { harness: "claude", query: "  ALP " },
  { harness: "claude", query: "codex" },
  { harness: "claude", query: "local" },
  { harness: "claude", query: "nothing" },
];

export const MCP_VECTORS: Record<string, () => string> = {
  "mcp/new-tag": () =>
    vectorFile(NEW_TAG_INPUTS.map((input) => ({ input, output: newMcpTag(input.server, input.existing).token }))),
  "mcp/tag-parts": () =>
    vectorFile(PARTS_INPUTS.map((input) => ({
      input,
      output: mcpTagParts(input.text, input.tags).map((part) => ({ text: part.text, token: part.tag?.token ?? null })),
    }))),
  "mcp/tagged-servers": () =>
    vectorFile(PARTS_INPUTS.map((input) => ({ input, output: taggedMcpServers(input.text, input.tags) }))),
  "mcp/context-text": () =>
    vectorFile(CONTEXT_INPUTS.map((input) => ({ input, output: mcpContextText(input.servers, input.text) }))),
  "mcp/picker-servers": () =>
    vectorFile(PICKER_INPUTS.map((input) => ({
      input: { ...input, connections: PICKER_CONNECTIONS, claudeHealth: PICKER_HEALTH },
      output: mcpPickerServers(PICKER_CONNECTIONS, input.harness, new Map(PICKER_HEALTH), input.query).map((row) => ({
        provider: row.provider,
        name: row.name,
        scope: row.scope,
        availability: row.availability,
        detail: row.detail,
      })),
    }))),
};
