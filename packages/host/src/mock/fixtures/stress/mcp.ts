import { wire } from "../../wire";
import { WORLD } from "../../world";
import { servers as demo } from "../demo/mcp";
export const servers = [...demo, wire("McpServer", { provider: "claude", name: "a-very-long-server-name-for-reference-material-and-layout-review", scope: "project", configPath: `${WORLD.stress[3]!.cwd}/.mcp.json`, transport: "http", enabled: true })];
export const health = "";
