import { wire } from "../../wire";
import { antigravity as demoAntigravity, claude as demoClaude, codex as demoCodex, opencode as demoOpencode } from "../demo/accounts";

export const claude = wire("AccountsSnapshot", {
  ...structuredClone(demoClaude),
  accounts: [
    ...structuredClone(demoClaude.accounts),
    {
      id: "expired",
      provider: "claude",
      kind: "oauth",
      identityKey: "expired/work",
      identity: {
        email:
          "very-long-account-name-in-the-engineering-organization@example.com",
        organization: "Engineering and infrastructure team",
        plan: "Max",
      },
      placeIds: [],
      pooled: true,
      status: "reconnect",
      expiresAt: 1,
      createdAt: 0,
    },
    {
      id: "uncertain",
      provider: "claude",
      kind: "token",
      identityKey: "token:uncertain",
      placeIds: [],
      pooled: true,
      status: "uncertain",
      expiresAt: 1,
      createdAt: 0,
    },
  ],
});
export const codex = wire("AccountsSnapshot", structuredClone(demoCodex));
/** OpenCode installed in a version the daemon can't drive, so its place can't be read. */
export const opencode = wire("AccountsSnapshot", {
  ...structuredClone(demoOpencode),
  places: demoOpencode.places.map((place) => ({
    ...place,
    login: null,
    unavailable: { reason: "version_unsupported", message: "OpenCode 1.18.31 isn't supported. Update to 2.x." },
  })),
});
export const antigravity = wire("AccountsSnapshot", structuredClone(demoAntigravity));
