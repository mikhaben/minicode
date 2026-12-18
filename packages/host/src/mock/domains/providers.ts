import type { FolderInspection, ProviderBinary } from "@minicode/protocol";
import { checkLimit, HostError } from "../../errors";
import type { MockContext, MockDomain } from "../state";
import { binaries, latest } from "../fixtures/demo/providers";
import { claim } from "../fixtures/empty/providers";
import { pi } from "../fixtures/stress/providers";
import * as remote from "../fixtures/demo/remote";
declare module "../state" {
  interface MockSlices {
    providers: { binaries: Record<string, ProviderBinary>; claimed: boolean };
  }
}
/** Each CLI's own data folder under the machine's home; OpenCode's is fixed. */
const NATIVE_FOLDER: Record<string, string> = {
  antigravity: ".gemini/antigravity-cli",
  claude: ".claude",
  codex: ".codex",
  opencode: ".local/share/opencode",
  pi: ".pi/agent",
};
const BINARY_NAME: Record<string, string> = { antigravity: "agy" };

/** The files `providers.inspectFolder` looks for (backend docs/protocol.md, data folders). */
const MARKERS: Record<string, string[]> = {
  claude: [".claude.json", "settings.json"],
  codex: ["config.toml", "auth.json"],
  pi: ["auth.json", "settings.json"],
};
/** The backend's `data_folder_chars`. */
const DATA_FOLDER_CHARS = 4096;

function updatable(provider: string) {
  if (!(provider in latest)) throw new HostError(`${provider} has no updater here`, { wire: { code: "unsupported", message: `${provider} has no updater here`, retryable: false, uncertain: false } });
  return latest[provider as keyof typeof latest];
}

function home(ctx: MockContext): string {
  return ctx.slice("backend").description.homeDir;
}

function dataFolder(ctx: MockContext, harness: string): string {
  return ctx.slice("settings").settings["providers.dataFolders"]?.[harness] ?? `${home(ctx)}/${NATIVE_FOLDER[harness]}`;
}

/**
 * The mock machine's folders: each CLI's own folder holds its files, a
 * `-work` copy of Claude's and Codex's folders does too, the home folder holds
 * none, and `.claude.json` is a file.
 */
function inspectFolder(ctx: MockContext, harness: string, path: string): FolderInspection {
  if (!Object.prototype.hasOwnProperty.call(MARKERS, harness) && harness !== "opencode")
    ctx.fail("bad_request", "unknown_harness", `Unknown harness ${harness}`);
  checkLimit("data_folder_chars", DATA_FOLDER_CHARS, [...path].length);
  if (!path.startsWith("/") && !path.startsWith("~/"))
    ctx.fail("bad_request", "invalid_path", "A data folder is an absolute path or starts with ~/");
  const root = home(ctx);
  const full = (path.startsWith("~/") ? `${root}/${path.slice(2)}` : path).replace(/\/+$/, "") || "/";
  const own = `${root}/${NATIVE_FOLDER[harness]}`;
  if (full === `${root}/.claude.json`) return { path: full, found: [], error: "not_a_directory" };
  if (full === own || full === `${own}-work`) return { path: full, found: MARKERS[harness] ?? [] };
  if (full === root) return { path: full, found: [], error: "no_markers" };
  return { path: full, found: [], error: "not_found" };
}

function inspect(
  ctx: MockContext,
  provider: string,
  binaryPath?: string | null,
): ProviderBinary {
  if (!Object.prototype.hasOwnProperty.call(binaries, provider))
    ctx.fail("bad_request", "unknown_harness", `Unknown harness ${provider}`);
  if (ctx.scenario === "empty")
    ctx.fail(
      "unavailable",
      "harness_not_installed",
      `${provider} is not installed`,
    );
  const binary = ctx.slice("providers").binaries[provider];
  if (
    binaryPath &&
    (!binaryPath.startsWith("/") || !binaryPath.endsWith(`/${BINARY_NAME[provider] ?? provider}`))
  )
    ctx.fail(
      "bad_request",
      "harness_binary_invalid",
      "Choose an absolute executable path named for the harness",
    );
  return { ...binary, path: binaryPath || binary.path, dataFolder: dataFolder(ctx, provider) };
}
export const providersDomain = {
  createSlice: (scenario, _workspace, world) => ({
    providers: {
      binaries: structuredClone(
        world?.remote
          ? remote.binaries
          : { ...binaries, ...(scenario === "stress" ? { pi } : {}) },
      ),
      claimed: false,
    },
  }),
  methods: {
    "providers.inspect": (ctx, params) =>
      inspect(ctx, params.provider, params.binaryPath),
    "providers.inspectFolder": (ctx, params) => inspectFolder(ctx, params.harness, params.path),
    "providers.setDataFolder": (ctx, params) => {
      const { harness } = params;
      if (harness === "opencode") ctx.fail("bad_request", "folder_fixed", "OpenCode's data folder can't be changed");
      if (!Object.prototype.hasOwnProperty.call(MARKERS, harness))
        ctx.fail("bad_request", "unknown_harness", `Unknown harness ${harness}`);
      const inspection = params.path == null ? null : inspectFolder(ctx, harness, params.path);
      if (inspection?.error) ctx.fail("bad_request", inspection.error, `${inspection.path} can't be ${harness}'s data folder`);
      const running = [...ctx.slice("sessions").values()].filter(({ session }) => session.harness === harness && session.busy).length;
      if (running > 0)
        ctx.fail("conflict", "folder_in_use", `${running} ${running === 1 ? "session uses" : "sessions use"} ${harness}'s data folder`);
      const settings = ctx.slice("settings");
      const folders = { ...settings.settings["providers.dataFolders"] };
      const native = !inspection || inspection.path === `${home(ctx)}/${NATIVE_FOLDER[harness]}`;
      if (native) delete folders[harness];
      else folders[harness] = inspection.path;
      settings.settings["providers.dataFolders"] = folders;
      settings.revision++;
      ctx.publish("settings", () => true, { kind: "event", data: structuredClone(settings), cursor: String(settings.revision) });
      return { path: dataFolder(ctx, harness), native };
    },
    "providers.update.check": (ctx) => {
      const state = ctx.slice("providers");
      if (ctx.scenario === "empty") return claim;
      const claimed = !state.claimed;
      state.claimed = true;
      return { claimed };
    },
    "providers.update.latest": (ctx, { provider }) => {
      inspect(ctx, provider);
      return updatable(provider);
    },
    "providers.update.run": (ctx, { provider }) => {
      inspect(ctx, provider);
      updatable(provider);
      return new Promise((resolve, reject) => {
        // Mock display interval so the update notice can show its running state.
        ctx.scheduler.setTimeout(() => {
          if (ctx.scenario === "stress") {
            const timedOut = provider === "codex";
            reject(
              new HostError(
                timedOut
                  ? "Update timed out; update_ms=300000, asked for 300001"
                  : "Update failed: the mock updater exited unsuccessfully",
                {
                  wire: {
                    code: timedOut ? "timeout" : "unavailable",
                    reason: timedOut ? "update_timed_out" : "update_failed",
                    message: timedOut
                      ? "Update timed out; update_ms=300000, asked for 300001"
                      : "Update failed: the mock updater exited unsuccessfully",
                    uncertain: timedOut,
                    retryable: !timedOut,
                  },
                },
              ),
            );
            return;
          }
          const binary = ctx.slice("providers").binaries[provider];
          binary.version = `${provider === "codex" ? "codex-cli " : provider === "pi" ? "pi " : ""}${latest[provider as keyof typeof latest].version}${provider === "claude" ? " (Claude Code)" : ""}`;
          resolve(structuredClone(binary));
        }, 120);
      });
    },
  },
  topics: {},
} satisfies MockDomain;
