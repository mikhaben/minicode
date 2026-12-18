import { expect, it } from "vitest";
import { appLabel, deviceKindLabel, formatSessionTitle, handoffLabel, harnessSwitchLabel, sessionDisplayTitle, sessionIdLine } from "./labels";

it("stores titles with the harness prefix and shows them without it", () => {
  expect(formatSessionTitle("codex", "  Fix the build ")).toBe("codex · Fix the build");
  expect(formatSessionTitle("claude", " ")).toBe("claude");
  expect(sessionDisplayTitle("codex · Fix the build", "codex")).toBe("Fix the build");
  expect(sessionDisplayTitle("claude", "claude")).toBe("New session");
  expect(sessionDisplayTitle("Claude Code", "claude")).toBe("New session");
  expect(sessionDisplayTitle("pi · Plan", "codex")).toBe("pi · Plan");
});

// Owner, 2026-10-13: one Copy session ID line for an agent. Defects: a harness id copied under the
// wrong name, a dangling harness part before the harness has an id, or another separator.
it("writes both session ids on one line, under each harness's own name", () => {
  expect(sessionIdLine("123-4122", "claude", "abc-123")).toBe("minicode-session-id:123-4122 claude-code-session-id:abc-123");
  expect(sessionIdLine("s1", "codex", "thread-9")).toBe("minicode-session-id:s1 codex-session-id:thread-9");
  expect(sessionIdLine("s1", "opencode", "ses_7")).toBe("minicode-session-id:s1 opencode-session-id:ses_7");
  expect(sessionIdLine("s1", "pi", "p-2")).toBe("minicode-session-id:s1 pi-session-id:p-2");
  expect(sessionIdLine("s1", "claude")).toBe("minicode-session-id:s1");
  expect(sessionIdLine("s1", "claude", null)).toBe("minicode-session-id:s1");
  expect(sessionIdLine("s1", "claude", "")).toBe("minicode-session-id:s1");
});

// D243: a harness switch during a turn waits for the turn. Defects: the line shows with no switch
// pending, names the old harness instead of the next one, or shows "· 0 omitted".
it("says which harness the next turn switches to, and where a handed-over turn came from", () => {
  expect(harnessSwitchLabel("codex", "claude")).toBe("Switches to Codex after this turn");
  expect(harnessSwitchLabel("codex", "codex")).toBeNull();
  expect(harnessSwitchLabel("codex", undefined)).toBeNull();
  expect(handoffLabel({ from: "claude", messages: 12, omitted: 0 })).toBe("Continued from Claude Code · 12 messages");
  expect(handoffLabel({ from: "pi", messages: 1, omitted: 0 })).toBe("Continued from Pi · 1 message");
  expect(handoffLabel({ from: "codex", messages: 9, omitted: 4 })).toBe("Continued from Codex · 9 messages · 4 omitted");
});

// Defect: a device row shows the raw app id, or hides an app this build doesn't name.
it("names the app a device acts for", () => {
  expect([appLabel("minicode"), appLabel("minibot"), appLabel("other-app")]).toEqual(["Minicode", "Mini", "other-app"]);
  // Defect: a kind label naming a product contradicts the app label beside it ("Minicode desktop · Mini").
  expect([deviceKindLabel("desktop"), deviceKindLabel("mobile"), deviceKindLabel("web"), deviceKindLabel("unknown")]).toEqual(["Computer", "Phone", "Browser", "Device"]);
});
