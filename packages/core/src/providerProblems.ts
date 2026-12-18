import type { FolderInspection, ProviderBinary } from "@minicode/protocol";
import { HARNESS_TITLE, type HarnessId } from "./labels";
import { isSupportedOpenCode, parseOpenCodeVersion, unsupportedOpenCodeMessage } from "./openCodeVersion";

/** Why a CLI path can't be used: the backend's error, or a version Minicode can't run. */
export function cliPathProblem(
  provider: HarnessId,
  inspection: Pick<ProviderBinary, "error" | "version">,
): string | null {
  if (inspection.error) return inspection.error;
  if (provider === "codex" && !/^codex-cli\s+\d+\.\d+\.\d+/.test(inspection.version ?? ""))
    return "Codex CLI returned an invalid version.";
  if (provider === "opencode") {
    const version = parseOpenCodeVersion(inspection.version ?? "");
    if (!version) return "OpenCode CLI returned an invalid version.";
    if (!isSupportedOpenCode(version)) return unsupportedOpenCodeMessage(version);
  }
  return null;
}

/** Why a folder can't be the CLI's data folder, from `providers.inspectFolder`. */
export function folderProblem(harness: HarnessId, inspection: FolderInspection): string | null {
  switch (inspection.error) {
    case undefined:
    case null:
      return null;
    case "not_found":
      return `No folder at ${inspection.path}.`;
    case "not_a_directory":
      return `${inspection.path} is a file.`;
    case "no_markers":
      return `${inspection.path} has no ${HARNESS_TITLE[harness]} files.`;
    default:
      return `${inspection.path} can't be ${HARNESS_TITLE[harness]}'s folder.`;
  }
}
