import { clampAppearance, type Appearance } from "@minicode/theme";
import { documentKey, type VersionedDoc } from "./versioned";

function object(data: unknown): data is Record<string, unknown> {
  return !!data && typeof data === "object" && !Array.isArray(data);
}

export const WORKSPACE_DOCUMENT: VersionedDoc<Record<string, unknown>> = {
  name: "workspace.snapshot", version: 1,
  parse(data) {
    return object(data) && Array.isArray(data.tabs) && typeof data.activeTabId === "string" ? data : undefined;
  },
};

export const IN_FLIGHT_DOCUMENT: VersionedDoc<{ sessionId: string; cwd: string }[]> = {
  name: "sessions.inFlight", version: 1,
  parse(data) {
    return Array.isArray(data) ? data.filter((row): row is { sessionId: string; cwd: string } =>
      object(row) && typeof row.sessionId === "string" && typeof row.cwd === "string") : undefined;
  },
};

export type RemoteProject = { key: string; environmentId: string; projectId: string; cwd: string };
export type RemoteDocument = Record<string, RemoteProject | string>;
export const REMOTE_DOCUMENT: VersionedDoc<RemoteDocument> = {
  name: "connections.remote", version: 1,
  parse(data) {
    if (!object(data)) return undefined;
    const entries: RemoteDocument = {};
    for (const [key, value] of Object.entries(data)) {
      if (key.startsWith("projects:") && object(value) &&
          typeof value.key === "string" && typeof value.environmentId === "string" &&
          typeof value.projectId === "string" && typeof value.cwd === "string") {
        entries[key] = { key: value.key, environmentId: value.environmentId, projectId: value.projectId, cwd: value.cwd };
      } else if ((key.startsWith("tabs:") || key.startsWith("worktrees:")) && typeof value === "string") entries[key] = value;
    }
    return entries;
  },
};

export const APPEARANCE_DOCUMENT: VersionedDoc<Appearance> = {
  name: "appearance", version: 1,
  parse: data => object(data) ? clampAppearance(data) : undefined,
};

export const APPEARANCE_DOC = documentKey(APPEARANCE_DOCUMENT);
