import { longProjectWorkspace, workspaceFixture } from "../../sessionFixtures";
import { wire } from "../../wire";

export const workspace = wire("ClientDocument", { key: "workspace.snapshot.v1", value: workspaceFixture("stress"), updatedAt: 1791460800000 });
export const namedWorkspaces = { "sidebar": wire("ClientDocument", { key: "workspace.snapshot.v1", value: workspaceFixture("stress", "sidebar"), updatedAt: 1791460800000 }), "long-session": wire("ClientDocument", { key: "workspace.snapshot.v1", value: workspaceFixture("stress", "long-session"), updatedAt: 1791460800000 }), "session-only": wire("ClientDocument", { key: "workspace.snapshot.v1", value: workspaceFixture("stress", "session-only"), updatedAt: 1791460800000 }) };
Object.assign(namedWorkspaces, { "long-project": wire("ClientDocument", { key: "workspace.snapshot.v1", value: longProjectWorkspace(), updatedAt: 1791460800000 }) });
