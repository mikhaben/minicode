import { wire } from "../../wire";

export const claude = wire("AccountsSnapshot", {
  manager: { status: "managing" },
  places: [
    {
      id: "default",
      provider: "claude",
      path: "/Users/demo/.claude",
      native: true,
      liveSessions: 2,
      harness: "claude",
      label: ".claude",
      spawnable: true,
      login: { accountId: "demo", kind: "oauth" },
    },
    {
      id: "@pi",
      provider: "claude",
      path: "/Users/demo/.pi/agent/auth.json",
      native: false,
      liveSessions: 0,
      harness: "pi",
      label: "pi",
      spawnable: false,
    },
  ],
  accounts: [
    {
      id: "parked",
      provider: "claude",
      kind: "oauth",
      identityKey: "ada/personal",
      identity: {
        email: "ada@example.com",
        name: "Ada",
        plan: "Max",
        organization: "Personal",
      },
      placeIds: [],
      pooled: true,
      status: "ok",
      createdAt: 0,
      parkedAt: 1791374400000,
    },
    {
      id: "demo",
      provider: "claude",
      kind: "oauth",
      identityKey: "bob/work",
      identity: {
        email: "bob@example.com",
        name: "Bob",
        plan: "Default_claude_max_20x",
        organization: "Engineering",
      },
      placeIds: ["default"],
      pooled: false,
      status: "ok",
      createdAt: 0,
    },
  ],
});
export const codex = wire("AccountsSnapshot", {
  manager: { status: "managing" },
  places: [
    {
      id: "default",
      provider: "codex",
      path: "/Users/demo/.codex",
      native: true,
      liveSessions: 0,
      harness: "codex",
      label: ".codex",
      spawnable: true,
      login: { accountId: "codex-demo", kind: "oauth" },
    },
  ],
  accounts: [
    {
      id: "codex-demo",
      provider: "codex",
      kind: "oauth",
      identityKey: "codex/demo",
      identity: { email: "demo@example.com", plan: "Pro" },
      placeIds: ["default"],
      pooled: false,
      status: "ok",
      createdAt: 0,
    },
  ],
});
/** OpenCode's one place: the active `opencode-go` key in OpenCode's own credential store. */
export const opencode = wire("AccountsSnapshot", {
  manager: { status: "managing" },
  places: [
    {
      id: "default",
      provider: "opencode",
      path: "/Users/demo/.local/share/opencode",
      native: true,
      liveSessions: 0,
      harness: "opencode",
      label: "opencode",
      spawnable: true,
      login: { accountId: "opencode-demo", kind: "key" },
    },
  ],
  accounts: [
    {
      id: "opencode-demo",
      provider: "opencode",
      kind: "key",
      identityKey: "key:opencode-demo",
      keyHint: "7f3a",
      placeIds: ["default"],
      pooled: true,
      status: "ok",
      createdAt: 0,
    },
  ],
});
export const antigravity = wire("AccountsSnapshot", {
  manager: { status: "managing" },
  places: [
    {
      id: "default",
      provider: "antigravity",
      path: "/Users/demo/.gemini/antigravity-cli",
      native: true,
      liveSessions: 0,
      harness: "antigravity",
      label: "antigravity",
      spawnable: true,
      login: { accountId: "google-demo", kind: "oauth" },
    },
  ],
  accounts: [
    {
      id: "google-demo",
      provider: "antigravity",
      kind: "oauth",
      identityKey: "google/demo",
      identity: { email: "alex@example.com", name: "Alex Chen", plan: "Pro" },
      placeIds: ["default"],
      pooled: false,
      status: "ok",
      createdAt: 0,
    },
  ],
});
/** A Claude sign-in by code, waiting for the code the page shows. */
export const signIn = wire("SignInProgress", {
  signinId: "signin-demo",
  provider: "claude",
  flow: "code",
  state: "waiting",
  url: "https://claude.ai/oauth/authorize?code=true&state=mock",
  expiresAt: 600_000,
});
