import { workspaceFixture } from "../../sessionFixtures";
import { wire } from "../../wire";

export const workspace = wire("ClientDocument", { key: "workspace.snapshot.v1", value: workspaceFixture("demo"), updatedAt: 1791460800000 });
export const namedWorkspaces = Object.fromEntries(["review", "terminal", "sidebar", "long-session", "session-only", "files-editor", "git-diff", "git-history", "session-with-files", "diff-tab", "home-draft", "sign-in-refusal"].map(name => [name, wire("ClientDocument", { key: "workspace.snapshot.v1", value: workspaceFixture("demo", name), updatedAt: 1791460800000 })]));
