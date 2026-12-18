import type { McpHealth, McpHealthState } from "@minicode/protocol";
import { harnessTitle } from "./labels";

/** An MCP server as a composer tag names it: the `mcp` topic's `McpServer` and the desktop's connection both fit. */
export type McpServerRef = {
  provider: string;
  name: string;
  scope: string;
  configPath: string;
};

export type McpTag = { server: McpServerRef; token: string };

/** Claude's per-project entries (`local`) and a project's config files belong to the folder; the rest is global. */
export function isProjectMcp(server: Pick<McpServerRef, "scope">): boolean {
  return server.scope === "project" || server.scope === "local";
}

/** A row's stable four-field identity, independent of health or enabled state. */
export function mcpServerKey(server: Readonly<McpServerRef>): string {
  return `${server.provider}\n${server.scope}\n${server.configPath}\n${server.name}`;
}

/** Whether two rows are the same server: one name can sit in several providers', scopes' or files' configs. */
export function sameMcpServer(a: McpServerRef, b: McpServerRef): boolean {
  return a.provider === b.provider && a.name === b.name && a.scope === b.scope && a.configPath === b.configPath;
}

/** The tag a picked server gets in the draft: `@mcp/<name>`, qualified by provider, then scope, while an earlier tag holds the shorter token. */
export function newMcpTag(server: McpServerRef, existing: readonly McpTag[]): McpTag {
  const used = new Set(existing.map((tag) => tag.token));
  const base = `@mcp/${server.name}`;
  const candidates = [
    base,
    `@mcp/${server.provider}/${server.name}`,
    `@mcp/${server.provider}/${server.scope}/${server.name}`,
  ];
  let token = candidates.find((candidate) => !used.has(candidate));
  if (!token) {
    let suffix = 2;
    while (used.has(`${candidates[2]}-${suffix}`)) suffix += 1;
    token = `${candidates[2]}-${suffix}`;
  }
  return { server, token };
}

/** The text split around the tags it still holds; a tag counts only as a whole word. */
export function mcpTagParts(
  text: string,
  tags: readonly McpTag[],
): { text: string; tag?: McpTag }[] {
  if (!text || tags.length === 0) return text ? [{ text }] : [];
  const parts: { text: string; tag?: McpTag }[] = [];
  let cursor = 0;
  while (cursor < text.length) {
    let hit: { start: number; tag: McpTag } | undefined;
    for (const tag of tags) {
      let start = text.indexOf(tag.token, cursor);
      while (start >= 0) {
        const end = start + tag.token.length;
        const before = start === 0 || /[\s([{]/.test(text[start - 1]);
        const after = end === text.length || /[\s)\]}.!?;,]/.test(text[end]);
        if (before && after) break;
        start = text.indexOf(tag.token, start + 1);
      }
      if (
        start >= 0 &&
        (!hit ||
          start < hit.start ||
          (start === hit.start && tag.token.length > hit.tag.token.length))
      ) {
        hit = { start, tag };
      }
    }
    if (!hit) break;
    if (hit.start > cursor) parts.push({ text: text.slice(cursor, hit.start) });
    parts.push({ text: hit.tag.token, tag: hit.tag });
    cursor = hit.start + hit.tag.token.length;
  }
  if (cursor < text.length) parts.push({ text: text.slice(cursor) });
  return parts;
}

/** The servers whose tags are still in the text. */
export function taggedMcpServers(text: string, tags: readonly McpTag[]): McpServerRef[] {
  const present = new Set(
    mcpTagParts(text, tags).flatMap((part) => (part.tag ? [part.tag.token] : [])),
  );
  return tags.filter((tag) => present.has(tag.token)).map((tag) => tag.server);
}

/** The message the harness receives: the tagged servers named in a line above the text. */
export function mcpContextText(servers: readonly McpServerRef[], text: string): string {
  if (servers.length === 0) return text;
  const names = servers
    .map((server) => `${JSON.stringify(server.name)} (${server.provider})`)
    .join(", ");
  return `MCP context: Use the configured server${servers.length === 1 ? "" : "s"} ${names} when relevant to this request.\n\n${text}`;
}

export type McpPickerInput = McpServerRef & { enabled?: boolean };
export type McpPickerServer<S extends McpPickerInput> = S & {
  availability: "available" | "authentication" | "unavailable";
  detail: string;
};

/** What a server's health reads as, in both apps' settings, sheets and pickers. */
export const MCP_HEALTH_LABEL: Record<McpHealthState, string> = {
  connected: "Connected",
  needsAuth: "Needs sign-in",
  failed: "Failed",
  pending: "Needs approval",
  disabled: "Disabled",
  notConfigured: "Not configured",
  unknown: "Unknown",
};

/** A health state's label; a state a newer daemon adds reads Unknown. */
export function mcpHealthLabel(state: McpHealthState): string {
  return MCP_HEALTH_LABEL[state] ?? MCP_HEALTH_LABEL.unknown;
}

/** The reason Claude printed after a status, `HTTP 404` of `✘ Failed to connect — HTTP 404`. */
export function mcpHealthReason(status: string): string | undefined {
  const at = status.indexOf(" — ");
  return at < 0 ? undefined : status.slice(at + " — ".length);
}

/**
 * What Claude printed beyond a server's state, for a line under its label, without the glyph or
 * the state's words: the reason after " — " (`mcpHealthReason`); else the words after " · "
 * (`tools fetch failed` of `! Connected · tools fetch failed`), a pending approval's parenthetical
 * (`run claude to approve` of `⏸ Pending approval (run claude to approve)`), or where and why a
 * server is disabled (`for this project (re-enable via /mcp)` of
 * `⊘ Disabled for this project (re-enable via /mcp)`). None for a status that only names its
 * state, such as `✔ Connected`.
 */
export function mcpHealthDetail(status: string): string | undefined {
  const reason = mcpHealthReason(status);
  if (reason !== undefined) return reason;
  const at = status.indexOf(" · ");
  if (at >= 0) return status.slice(at + " · ".length);
  return /pending approval \((.+)\)$/i.exec(status)?.[1] ?? /disabled (.+)$/i.exec(status)?.[1];
}

/** Health that keeps a server of the session's harness from being picked: it can't connect, isn't approved, is off for the folder or lacks configuration. */
const UNUSABLE: ReadonlySet<McpHealthState> = new Set(["failed", "pending", "disabled", "notConfigured"]);

/**
 * The composer's MCP picker rows for a session's harness: its own enabled servers can be picked,
 * one that needs signing in shows it, one whose health makes it unusable can't be picked and says
 * why, and every other provider's shows as unavailable. Usable rows first, then by name and
 * provider.
 */
export function mcpPickerServers<S extends McpPickerInput>(
  connections: readonly S[],
  harness: string,
  claudeHealth: ReadonlyMap<string, McpHealthState>,
  query: string,
): McpPickerServer<S>[] {
  const search = query.trim().toLowerCase();
  const priority = { available: 0, authentication: 1, unavailable: 2 };
  return connections
    .filter((server) =>
      `${server.name} ${harnessTitle(server.provider)} ${server.scope}`
        .toLowerCase()
        .includes(search),
    )
    .map((server) => {
      const health =
        server.provider === "claude"
          ? claudeHealth.get(server.name)
          : undefined;
      const matches = server.provider === harness;
      const disabled = server.enabled === false;
      const authentication = matches && health === "needsAuth";
      const unusable = matches && health !== undefined && UNUSABLE.has(health);
      return {
        ...server,
        availability:
          !matches || disabled || unusable
            ? ("unavailable" as const)
            : authentication
              ? ("authentication" as const)
              : ("available" as const),
        detail: !matches
          ? "Different provider"
          : disabled
            ? "Disabled in provider configuration"
            : (unusable || authentication) && health
              ? mcpHealthLabel(health)
              : "Configured for this provider",
      };
    })
    .sort(
      (a, b) =>
        priority[a.availability] - priority[b.availability] ||
        a.name.localeCompare(b.name) ||
        a.provider.localeCompare(b.provider),
    );
}

/** How a status reads at a glance: green only for a live connection, amber for what the user can fix, red for a failure, grey otherwise. */
export type McpStatusTone = "ok" | "attention" | "failed" | "neutral";
export type McpServerStatus = {
  label: string;
  tone: McpStatusTone;
  /** What the CLI printed beyond the state (`mcpHealthDetail`), or its whole line when the state is Unknown. */
  detail?: string;
};

const HEALTH_TONE: Record<McpHealthState, McpStatusTone> = {
  connected: "ok",
  needsAuth: "attention",
  failed: "failed",
  pending: "attention",
  disabled: "neutral",
  notConfigured: "attention",
  unknown: "neutral",
};

/**
 * The one status a server shows on both apps, never blank: Disabled from its config; else the
 * health Claude reported; else, for a Claude server, Checking until the machine's first health read
 * ends and Unknown after it; else Enabled, since no other CLI reports health.
 */
export function mcpServerStatus(
  server: { provider: string; enabled?: boolean; health?: McpHealth | null },
  listing: { checkedAt?: number | null; healthError?: string | null },
): McpServerStatus {
  if (server.enabled === false) return { label: "Disabled", tone: "neutral" };
  const { health } = server;
  if (health) {
    const known = health.state in HEALTH_TONE && health.state !== "unknown";
    const detail = known ? mcpHealthDetail(health.status) : health.status;
    return { label: mcpHealthLabel(health.state), tone: HEALTH_TONE[health.state] ?? "neutral", ...(detail ? { detail } : {}) };
  }
  if (server.provider !== "claude") return { label: "Enabled", tone: "neutral" };
  return { label: listing.checkedAt == null && !listing.healthError ? "Checking" : mcpHealthLabel("unknown"), tone: "neutral" };
}
