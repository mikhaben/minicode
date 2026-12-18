import { wire } from "../../wire";

const sessionReset = Date.now() + (3 * 60 + 54) * 60_000;
const weeklyReset = Date.now() + (6 * 24 + 7) * 3_600_000;
const session = (usedPercent: number, resetsAt = sessionReset) => ({ kind: "session" as const, label: "5-hour", usedPercent, windowMinutes: 300, resetsAt });
const weekly = (usedPercent: number, resetsAt = weeklyReset) => ({ kind: "weekly" as const, label: "Weekly", usedPercent, windowMinutes: 10_080, resetsAt });

/** The Ultra login a folder holds: Anthropic removed Ultra's 5-hour limit, so it has only its week. */
export const claude = wire("UsageResult", {
  kind: "fetch",
  usage: {
    windows: [weekly(18)],
    resets: [
      { id: "claude-grant", title: "New model launch: one Fable reset", expiresAt: weeklyReset },
      { id: "claude-held", title: "Fable reset", expiresAt: weeklyReset, unavailable: "Usable once you reach a limit it refills" },
    ],
  },
});
export const poolClaude = wire("UsageResult", {
  kind: "fetch",
  usage: { windows: [session(42), weekly(18)], resets: [] },
});
export const codex = wire("UsageResult", {
  kind: "fetch",
  usage: { windows: [session(87), weekly(32)], resets: [{ id: "demo-credit", title: "Full reset" }], identityKey: "codex/demo" },
});
export const poolCodex = wire("UsageResult", {
  kind: "fetch",
  usage: { windows: [session(23), weekly(12)], resets: [] },
});
export const pi = wire("UsageResult", {
  kind: "fetch",
  usage: { windows: [session(42), weekly(18)], resets: [] },
});
export const opencode = wire("UsageResult", {
  kind: "fetch",
  usage: { windows: [], resets: [], failure: { reason: "notSignedIn", message: "OpenCode Go not connected" } },
});
export const antigravity = wire("UsageResult", {
  kind: "fetch",
  usage: {
    windows: [session(64), weekly(21)],
    resets: [],
    identityKey: "google/demo",
  },
});
export const poolAntigravity = wire("UsageResult", {
  kind: "fetch",
  usage: {
    windows: [session(18), weekly(9)],
    resets: [],
  },
});
