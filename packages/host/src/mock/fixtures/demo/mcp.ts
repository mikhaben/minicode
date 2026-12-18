import { wire } from "../../wire";
import { HOME, WORLD } from "../../world";
export const servers = [
  wire("McpServer", { provider: "claude", name: "docs", scope: "project", configPath: `${WORLD.demo[0]!.cwd}/.mcp.json`, transport: "stdio", enabled: true }),
  wire("McpServer", { provider: "codex", name: "reference", scope: "user", configPath: `${HOME}/.codex/config.toml`, transport: "http", enabled: true }),
  wire("McpServer", { provider: "opencode", name: "issues", scope: "user", configPath: `${HOME}/.config/opencode/opencode.json`, transport: "http", enabled: false }),
];
export const health = "docs: node docs-server - Connected";
