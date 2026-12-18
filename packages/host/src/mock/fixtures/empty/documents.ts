import { workspaceFixture } from "../../sessionFixtures";
import { wire } from "../../wire";

export const workspace = wire("ClientDocument", { key: "workspace.snapshot.v1", value: workspaceFixture("empty"), updatedAt: 1791460800000 });
export const namedWorkspaces = { "sidebar": wire("ClientDocument", { key: "workspace.snapshot.v1", value: workspaceFixture("empty", "sidebar"), updatedAt: 1791460800000 }), "long-session": wire("ClientDocument", { key: "workspace.snapshot.v1", value: workspaceFixture("empty", "long-session"), updatedAt: 1791460800000 }), "session-only": wire("ClientDocument", { key: "workspace.snapshot.v1", value: workspaceFixture("empty", "session-only"), updatedAt: 1791460800000 }) };
