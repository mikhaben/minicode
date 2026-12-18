import { wire } from "../../wire";

export const plugins = wire("PluginsListResult", {
  folder: "/synthetic/minicode/plugins",
  truncated: false,
  plugins: [
    {
      id: "broken", badges: [], digest: "", enabled: false, changed: false,
      problem: "badges must contain between 1 and 4 entries",
    },
    {
      id: "ci-status", name: "CI status", version: "1.0.0",
      badges: [{ key: "status", command: ["./status.sh"] }],
      digest: "c".repeat(64), enabled: false, changed: false,
      lastError: { at: 0, badgeKey: "status", message: "Command exited with status 1" },
    },
    {
      id: "edited", name: "Edited plugin", version: "1.0.0",
      badges: [{ key: "status", command: ["./status.sh"] }],
      digest: "e".repeat(64), enabled: false, changed: true,
    },
    {
      id: "git-dirty", name: "Git changes", version: "1.0.0",
      badges: [{ key: "changes", command: ["./changes.sh"] }],
      commands: [
        { id: "docs", title: "Git docs", icon: "pen", action: { kind: "url.open", url: "https://example.invalid/git" } },
        { id: "paste", title: "Paste", icon: "clipboard", action: { kind: "composer.paste" } },
      ],
      placements: [
        { slot: "composer.actions", commandId: "paste" },
        { slot: "session.toolbar", commandId: "docs" },
      ],
      settings: [
        { id: "short", label: "Short counts", control: { kind: "toggle", default: true, value: true } },
        { id: "scope", label: "Count", control: {
          kind: "select", default: "all", value: "all",
          options: [{ value: "all", label: "All changes" }, { value: "staged", label: "Staged only" }],
        } },
        { id: "prefix", label: "Prefix", control: { kind: "text", default: "", value: "" } },
      ],
      digest: "a".repeat(64), enabled: false, changed: false,
    },
  ],
});
