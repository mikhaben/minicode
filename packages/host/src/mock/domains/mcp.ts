import type { McpHealth, McpServer, McpServers } from "@minicode/protocol";
import * as demo from "../fixtures/demo/mcp";
import * as empty from "../fixtures/empty/mcp";
import * as stress from "../fixtures/stress/mcp";
import type { MockContext, MockDomain } from "../state";
import { localWorld } from "../worldDescriptor";
import { mcpFixtures } from "../contextFixtures";

declare module "../state" {
  interface MockSlices {
    mcp: {
      servers: McpServer[];
      health: string;
      /** Each watched folder's last Claude listing, as the daemon keeps it (`mcp_watch.rs`). */
      listed: Map<string, Pick<McpServers, "checkedAt" | "healthError"> & { health: Map<string, string> }>;
      revision: number;
    };
  }
}
const fixtures = { demo, empty, stress, agents: demo };
function folder(ctx: MockContext, cwd: string) {
  const path = cwd.replace(/^~(?=\/|$)/, ctx.world.home).replace(/\/$/, "");
  if (path !== ctx.world.home && !ctx.world.projects.some(project => project.cwd === path || project.worktrees?.some(tree => tree.path === path)) && !ctx.slice("projects").some(project => project.cwd === path)) ctx.fail("bad_request", undefined, "Project directory does not exist");
  return path;
}
/** What `claude mcp list` prints for the folder: `name: command - status` for each Claude server it sees. */
function claudeList(ctx: MockContext, cwd: string): string {
  if (ctx.scenario === "stress") ctx.fail("unavailable", undefined, "Claude MCP status unavailable in the stress scenario");
  const state = ctx.slice("mcp");
  return state.health.split("\n").filter(line => state.servers.some(server => server.provider === "claude" && visible(server, cwd) && line.startsWith(server.name + ":"))).join("\n");
}
/** A server's health as the daemon classifies Claude's status, without the reason after ` — ` (`mcp_watch.rs` `health_state`). */
function healthOf(status: string): McpHealth {
  const words = status.split(" — ")[0]!;
  const state = /auth|sign.?in/i.test(words) ? "needsAuth" : /pending approval/i.test(words) ? "pending" : /disabled/i.test(words) ? "disabled"
    : /not configured/i.test(words) ? "notConfigured" : /fail|error/i.test(words) ? "failed" : /connected/i.test(words) ? "connected" : "unknown";
  return { state, status };
}
function discover(ctx: MockContext, cwd: string): McpServer[] {
  return structuredClone(ctx.slice("mcp").servers.filter(server => visible(server, cwd)).sort((a, b) => `${a.provider}:${a.name}:${a.scope}:${a.configPath}`.localeCompare(`${b.provider}:${b.name}:${b.scope}:${b.configPath}`)));
}
/** The `mcp {cwd}` value: the folder's servers, each Claude one with its health from the folder's last listing. */
function served(ctx: MockContext, cwd: string): McpServers {
  const listed = ctx.slice("mcp").listed.get(cwd);
  const servers = discover(ctx, cwd).map(server => {
    const status = server.provider === "claude" ? listed?.health.get(server.name) : undefined;
    return status === undefined ? server : { ...server, health: healthOf(status) };
  });
  return { servers, ...(listed?.checkedAt != null ? { checkedAt: listed.checkedAt } : {}), ...(listed?.healthError ? { healthError: listed.healthError } : {}) };
}
/** Runs the folder's Claude listing, keeping its last health when it fails, and pushes the folder's value. */
function relist(ctx: MockContext, cwd: string) {
  const state = ctx.slice("mcp"), last = state.listed.get(cwd);
  try {
    const health = new Map(claudeList(ctx, cwd).split("\n").flatMap(line => {
      const match = line.match(/^([A-Za-z0-9_-]+):\s+(.+)$/);
      if (!match) return [];
      const [head, ...reason] = match[2]!.split(" — ");
      const parts = head!.split(" - "), status = parts[parts.length - 1]!;
      return [[match[1]!, reason.length ? `${status} — ${reason.join(" — ")}` : status] as const];
    }));
    state.listed.set(cwd, { health, checkedAt: ctx.scheduler.now() });
  } catch (error) {
    state.listed.set(cwd, { health: last?.health ?? new Map(), ...(last?.checkedAt != null ? { checkedAt: last.checkedAt } : {}), healthError: error instanceof Error ? error.message : String(error) });
  }
  push(ctx, cwd);
}
function push(ctx: MockContext, cwd: string) {
  const state = ctx.slice("mcp");
  ctx.publish("mcp", params => params.cwd.replace(/^~(?=\/|$)/, ctx.world.home).replace(/\/$/, "") === cwd, { kind: "event", data: served(ctx, cwd), cursor: String(++state.revision) });
}
function visible(server: McpServer, cwd: string) {
  const folder = server.configPath.slice(0, server.configPath.lastIndexOf("/"));
  return server.scope === "user" || cwd === folder || cwd.startsWith(folder + "/");
}
export const mcpDomain = {
  createSlice: (scenario, _workspace, world = localWorld(scenario)) => ({ mcp: { servers: mcpFixtures(fixtures[scenario].servers, world), health: fixtures[scenario].health, listed: new Map(), revision: 1 } }),
  methods: {
    /** Answers at once; the folder's Claude listing runs in the background and pushes the value, as the daemon does. */
    "mcp.refresh": (ctx, { cwd }) => {
      const path = folder(ctx, cwd);
      ctx.scheduler.setTimeout(() => relist(ctx, path), 0);
      return { ok: true };
    },
  },
  topics: {
    /** Opens at once from discovery and the folder's last listing; the listing runs in the background and pushes. */
    mcp: (ctx, params, sink) => {
      let cwd: string;
      try { cwd = folder(ctx, params.cwd); } catch { sink.end("not_found"); return { close() {} }; }
      const state = ctx.slice("mcp");
      sink.snapshot(served(ctx, cwd), String(state.revision));
      if (!state.listed.has(cwd)) state.listed.set(cwd, { health: new Map() });
      const cancel = ctx.scheduler.setTimeout(() => relist(ctx, cwd), 0);
      return { close: cancel };
    },
  },
} satisfies MockDomain;
