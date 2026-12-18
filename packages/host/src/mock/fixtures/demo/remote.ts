import { wire } from "../../wire";
import { settings as local } from "./settings";

/**
 * The mock remote machine's own setup (Gateway server, `mock-remote`): its
 * logins, usage, CLIs and settings, so a call naming that machine never
 * answers with this computer's.
 */

const sessionReset = Date.now() + (1 * 60 + 12) * 60_000;
const weeklyReset = Date.now() + (3 * 24 + 2) * 3_600_000;

export const claude = wire("AccountsSnapshot", {
  manager: { status: "managing" },
  places: [
    {
      id: "default",
      provider: "claude",
      path: "/home/demo/.claude",
      native: true,
      liveSessions: 1,
      harness: "claude",
      label: ".claude",
      spawnable: true,
      login: { accountId: "gateway-ops", kind: "oauth" },
    },
    {
      id: "@pi",
      provider: "claude",
      path: "/home/demo/.pi/agent/auth.json",
      native: false,
      liveSessions: 0,
      harness: "pi",
      label: "pi",
      spawnable: false,
    },
  ],
  accounts: [
    {
      id: "gateway-ops",
      provider: "claude",
      kind: "oauth",
      identityKey: "ops/gateway",
      identity: {
        email: "ops@example.com",
        name: "Ops",
        plan: "Team",
        organization: "Gateway",
      },
      placeIds: ["default"],
      pooled: false,
      status: "ok",
      createdAt: 0,
    },
    {
      id: "gateway-token",
      provider: "claude",
      kind: "token",
      identityKey: "token:gateway",
      placeIds: [],
      pooled: true,
      status: "ok",
      createdAt: 0,
      parkedAt: 1791374400000,
    },
  ],
});

export const codex = wire("AccountsSnapshot", {
  manager: { status: "managing" },
  places: [
    {
      id: "default",
      provider: "codex",
      path: "/home/demo/.codex",
      native: true,
      liveSessions: 0,
      harness: "codex",
      label: ".codex",
      spawnable: true,
      login: { accountId: "gateway-codex", kind: "oauth" },
    },
  ],
  accounts: [
    {
      id: "gateway-codex",
      provider: "codex",
      kind: "oauth",
      identityKey: "codex/gateway",
      identity: { email: "ci@example.com", plan: "Plus" },
      placeIds: ["default"],
      pooled: false,
      status: "ok",
      createdAt: 0,
    },
  ],
});

/** No OpenCode key on this machine yet. */
export const opencode = wire("AccountsSnapshot", {
  manager: { status: "managing" },
  places: [
    {
      id: "default",
      provider: "opencode",
      path: "/home/demo/.local/share/opencode",
      native: true,
      liveSessions: 0,
      harness: "opencode",
      label: "opencode",
      spawnable: true,
      login: null,
    },
  ],
  accounts: [],
});

export const antigravity = wire("AccountsSnapshot", {
  manager: { status: "managing" },
  places: [
    {
      id: "default",
      provider: "antigravity",
      path: "/home/demo/.gemini/antigravity-cli",
      native: true,
      liveSessions: 0,
      harness: "antigravity",
      label: "antigravity",
      spawnable: true,
      login: { accountId: "gateway-google", kind: "oauth" },
    },
  ],
  accounts: [
    {
      id: "gateway-google",
      provider: "antigravity",
      kind: "oauth",
      identityKey: "google/gateway",
      identity: { email: "google-ci@example.com", name: "Gateway Google", plan: "Pro" },
      placeIds: ["default"],
      pooled: false,
      status: "ok",
      createdAt: 0,
    },
  ],
});

export const claudeUsage = wire("UsageResult", {
  kind: "fetch",
  usage: {
    windows: [
      { kind: "session", label: "5-hour", usedPercent: 9, windowMinutes: 300, resetsAt: sessionReset },
      { kind: "weekly", label: "Weekly", usedPercent: 61, windowMinutes: 10_080, resetsAt: weeklyReset },
    ],
    resets: [],
  },
});

export const codexUsage = wire("UsageResult", {
  kind: "fetch",
  usage: {
    windows: [
      { kind: "session", label: "5-hour", usedPercent: 4, windowMinutes: 300, resetsAt: sessionReset },
      { kind: "weekly", label: "Weekly", usedPercent: 55, windowMinutes: 10_080, resetsAt: weeklyReset },
    ],
    resets: [],
    identityKey: "codex/gateway",
  },
});

export const antigravityUsage = wire("UsageResult", {
  kind: "fetch",
  usage: {
    windows: [
      { kind: "session", label: "5-hour", usedPercent: 12, windowMinutes: 300, resetsAt: sessionReset },
      { kind: "weekly", label: "Weekly", usedPercent: 28, windowMinutes: 10_080, resetsAt: weeklyReset },
    ],
    resets: [],
    identityKey: "google/gateway",
  },
});

export const binaries = {
  claude: wire("ProviderBinary", { path: "/home/demo/.local/bin/claude", version: "2.1.280 (Claude Code)" }),
  codex: wire("ProviderBinary", { path: "/usr/local/bin/codex", version: "codex-cli 0.158.0" }),
  opencode: wire("ProviderBinary", { path: "/home/demo/.opencode/bin/opencode", version: "2.0.24" }),
  pi: wire("ProviderBinary", { path: "/home/demo/.npm-global/bin/pi", version: "pi 0.60.0" }),
};

/** Its own new-chat default, hooks off, and its own login names. */
export const settings = wire("SettingsState", {
  revision: 1,
  settings: {
    ...structuredClone(local.settings),
    "models.defaults": {
      defaultHarness: "claude",
      defaultModels: { claude: "claude:sonnet-5-5", codex: "codex:gpt-6-1" },
      defaultModelSettings: {},
    },
    "models.lastUsed": { harness: "codex", model: "codex:gpt-6-1", settingsByHarness: {} },
    "providers.claudeHooks": false,
    "accounts.labels": { "account:gateway-ops": "Ops" },
    "accounts.manageCredentials": true,
  },
});
