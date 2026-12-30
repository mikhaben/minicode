import { wire } from "../../wire";
export const binaries = {
  claude: wire("ProviderBinary", {
    path: "/mock/bin/claude",
    version: "2.1.284 (Claude Code)",
  }),
  codex: wire("ProviderBinary", {
    path: "/mock/bin/codex",
    version: "codex-cli 0.159.2",
  }),
  opencode: wire("ProviderBinary", {
    path: "/mock/bin/opencode",
    version: "2.0.25",
  }),
  pi: wire("ProviderBinary", { path: "/mock/bin/pi", version: "pi 0.60.0" }),
  antigravity: wire("ProviderBinary", { path: "/mock/bin/agy", version: "1.5.23" }),
};
export const latest = {
  claude: wire("LatestVersion", { version: "2.1.285" }),
  codex: wire("LatestVersion", { version: "0.159.3" }),
  opencode: wire("LatestVersion", { version: "2.0.26" }),
  pi: wire("LatestVersion", { version: "0.60.1" }),
  antigravity: wire("LatestVersion", { version: "1.6.4" }),
};
