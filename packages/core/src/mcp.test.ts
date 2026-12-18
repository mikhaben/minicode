import { expect, it } from "vitest";
import type { McpHealthState } from "@minicode/protocol";
import {
  mcpContextText,
  mcpHealthDetail,
  mcpHealthLabel,
  mcpHealthReason,
  mcpPickerServers,
  mcpServerKey,
  mcpServerStatus,
  sameMcpServer,
  mcpTagParts,
  newMcpTag,
  taggedMcpServers,
  type McpPickerInput,
} from "./mcp";

const servers: (McpPickerInput & { transport: string })[] = [
  {
    provider: "codex",
    name: "other",
    scope: "user",
    configPath: "/codex",
    transport: "stdio",
  },
  {
    provider: "claude",
    name: "needs-login",
    scope: "user",
    configPath: "/claude",
    transport: "http",
  },
  {
    provider: "claude",
    name: "docs",
    scope: "project",
    configPath: "/repo/.mcp.json",
    transport: "stdio",
  },
];

it("keys all four identity fields in the existing order, independent of health", () => {
  const server = { provider: "claude", scope: "user", configPath: "/config", name: "docs" };
  expect(mcpServerKey(server)).toBe("claude\nuser\n/config\ndocs");
  const changedHealth = { ...server, enabled: false, health: { state: "failed", status: "Failed" } };
  expect(mcpServerKey(changedHealth)).toBe("claude\nuser\n/config\ndocs");
  expect(sameMcpServer(server, changedHealth)).toBe(true);
  for (const other of [
    { ...server, provider: "codex" },
    { ...server, scope: "project" },
    { ...server, configPath: "/other" },
    { ...server, name: "other" },
  ]) {
    expect(mcpServerKey(other)).not.toBe(mcpServerKey(server));
    expect(sameMcpServer(server, other)).toBe(false);
  }
});

it("keeps fieldwise server equality even when the unchanged key encoding collides", () => {
  const a = { provider: "claude\nuser", scope: "project", configPath: "/config", name: "docs" };
  const b = { provider: "claude", scope: "user\nproject", configPath: "/config", name: "docs" };
  expect(mcpServerKey(a)).toBe(mcpServerKey(b));
  expect(sameMcpServer(a, b)).toBe(false);
});

it("prioritizes usable servers while retaining authentication and other providers", () => {
  const ranked = mcpPickerServers(
    servers,
    "claude",
    new Map([["needs-login", "needsAuth"]]),
    "",
  );
  expect(ranked.map((server) => [server.name, server.availability])).toEqual([
    ["docs", "available"],
    ["needs-login", "authentication"],
    ["other", "unavailable"],
  ]);
  expect(
    mcpPickerServers(servers, "claude", new Map(), "codex").map(
      (server) => server.name,
    ),
  ).toEqual(["other"]);
});

it("adds only selected server names to outgoing context", () => {
  expect(mcpContextText([servers[2]], "Find the docs")).toContain(
    '"docs" (claude)',
  );
  expect(mcpContextText([], "Find the docs")).toBe("Find the docs");
});

it("makes disabled provider entries unselectable even when health says Connected", () => {
  for (const provider of ["claude", "codex", "opencode"] as const) {
    const [server] = mcpPickerServers(
      [{ ...servers[2], provider, enabled: false }],
      provider,
      new Map([["docs", "connected"]]),
      "",
    );
    expect(server.availability).toBe("unavailable");
    expect(server.detail).toBe("Disabled in provider configuration");
  }
});

it("keeps MCP references inline and only uses tags still in the draft", () => {
  const docs = newMcpTag(servers[2], []);
  const anotherDocs = newMcpTag({ ...servers[2], provider: "codex" }, [docs]);
  expect(docs.token).toBe("@mcp/docs");
  expect(anotherDocs.token).toBe("@mcp/codex/docs");
  const text = `Ask ${docs.token} about this, then ${anotherDocs.token}.`;
  expect(
    mcpTagParts(text, [docs, anotherDocs]).filter((part) => part.tag),
  ).toHaveLength(2);
  expect(taggedMcpServers(text, [docs, anotherDocs])).toHaveLength(2);
  expect(taggedMcpServers(`Ask ${docs.token}2 about this`, [docs])).toEqual([]);
  expect(taggedMcpServers("Ask about this", [docs])).toEqual([]);
});

// Both apps send what these build. Defect: a tag or context line that differs from the desktop's,
// so the agent reads another message for the same pick on the phone.
it("qualifies a tag by provider, then scope, then a number, and names tagged servers above the text", () => {
  const tags = [newMcpTag(servers[2], [])];
  for (let count = 0; count < 3; count += 1) tags.push(newMcpTag(servers[2], tags));
  expect(tags.map((tag) => tag.token)).toEqual([
    "@mcp/docs",
    "@mcp/claude/docs",
    "@mcp/claude/project/docs",
    "@mcp/claude/project/docs-2",
  ]);
  const text = `Ask ${tags[0].token} and ${tags[1].token}`;
  expect(mcpContextText(taggedMcpServers(text, tags), text)).toBe(
    `MCP context: Use the configured servers "docs" (claude), "docs" (claude) when relevant to this request.\n\n${text}`,
  );
});

// Coordinator follow-up (2026-10-13): the desktop renders every state Claude reports as the phone
// does. Defects: a server Claude reports as failed, awaiting approval, off for the folder or
// unconfigured can be picked or shows no reason, a state without the phone's label, or an
// unknown state that blocks picking.
it("labels every health state and keeps unusable ones from being picked", () => {
  const states = ["connected", "needsAuth", "failed", "pending", "disabled", "notConfigured", "unknown"] as const;
  expect(states.map(mcpHealthLabel)).toEqual(["Connected", "Needs sign-in", "Failed", "Needs approval", "Disabled", "Not configured", "Unknown"]);
  expect(mcpHealthLabel("warming" as McpHealthState)).toBe("Unknown");
  const rows = states.map((state) => ({ ...servers[2], name: state }));
  const ranked = mcpPickerServers(rows, "claude", new Map(states.map((state) => [state, state])), "");
  expect(ranked.map((server) => [server.name, server.availability, server.detail])).toEqual([
    ["connected", "available", "Configured for this provider"],
    ["unknown", "available", "Configured for this provider"],
    ["needsAuth", "authentication", "Needs sign-in"],
    ["disabled", "unavailable", "Disabled"],
    ["failed", "unavailable", "Failed"],
    ["notConfigured", "unavailable", "Not configured"],
    ["pending", "unavailable", "Needs approval"],
  ]);
});

it("separates the reason Claude printed from its status", () => {
  expect(mcpHealthReason("✘ Failed to connect — HTTP 404 — Not Found")).toBe("HTTP 404 — Not Found");
  expect(mcpHealthReason("✔ Connected")).toBeUndefined();
});

// Coordinator (2026-10-13): the words a label loses go under it. Defects: a status's extra words
// dropped, or shown with the CLI's glyph or the state's own words repeated.
it("reads what Claude printed beyond a server's state, without the glyph or the state's words", () => {
  expect(mcpHealthDetail("✘ Failed to connect — HTTP 404")).toBe("HTTP 404");
  expect(mcpHealthDetail("! Connected · tools fetch failed")).toBe("tools fetch failed");
  expect(mcpHealthDetail("⏸ Pending approval (run `claude` to approve)")).toBe("run `claude` to approve");
  expect(mcpHealthDetail("⊘ Disabled for this project (re-enable via /mcp)")).toBe("for this project (re-enable via /mcp)");
  for (const status of ["✔ Connected", "! Needs authentication", "- Not configured", "✘ Failed to connect", "⏸ Pending approval", "⊘ Disabled"]) {
    expect(mcpHealthDetail(status)).toBeUndefined();
  }
});

// Owner report (2026-10-13, viky-voice and node_repl showed no status) and the coordinator's
// follow-up that both apps read a status alike. Defects: a health state Claude reports, or one a
// newer daemon adds, shows nothing; a Claude server is blank before or after the machine's listing;
// a server of a CLI without a health probe is blank; green for anything but Connected; what Claude
// printed beyond the state lost, or an unclassified line hidden behind Unknown.
it("gives every server one status, toned alike on both apps, with what Claude added", () => {
  const server = (provider: string, extra: { enabled?: boolean; health?: { state: McpHealthState; status: string } } = {}) => ({ provider, enabled: true, ...extra });
  const checked = { checkedAt: 1 };
  const states = [
    ["connected", "✔ Connected", "Connected", "ok", undefined],
    ["needsAuth", "! Needs authentication", "Needs sign-in", "attention", undefined],
    ["failed", "✘ Failed to connect — HTTP 404", "Failed", "failed", "HTTP 404"],
    ["failed", "! Connected · tools fetch failed", "Failed", "failed", "tools fetch failed"],
    ["pending", "⏸ Pending approval (run `claude` to approve)", "Needs approval", "attention", "run `claude` to approve"],
    ["disabled", "⊘ Disabled for this project (re-enable via /mcp)", "Disabled", "neutral", "for this project (re-enable via /mcp)"],
    ["notConfigured", "- Not configured", "Not configured", "attention", undefined],
    ["unknown", "? Warming up", "Unknown", "neutral", "? Warming up"],
    ["warming", "? Warming", "Unknown", "neutral", "? Warming"],
  ] as const;
  for (const [state, status, label, tone, detail] of states) {
    expect(mcpServerStatus(server("claude", { health: { state: state as McpHealthState, status } }), checked), status).toEqual({ label, tone, ...(detail ? { detail } : {}) });
  }
  expect(mcpServerStatus(server("claude"), {}).label).toBe("Checking");
  expect(mcpServerStatus(server("claude"), checked).label).toBe("Unknown");
  expect(mcpServerStatus(server("claude"), { healthError: "claude mcp list timed out" }).label).toBe("Unknown");
  expect(mcpServerStatus(server("codex"), {}).label).toBe("Enabled");
  expect(mcpServerStatus(server("opencode"), checked).label).toBe("Enabled");
  expect(mcpServerStatus(server("codex", { enabled: false }), {}).label).toBe("Disabled");
  expect(mcpServerStatus(server("claude", { enabled: false, health: { state: "connected", status: "✔ Connected" } }), checked).label).toBe("Disabled");
});
