import { WORLD } from "../../world";
import { wire } from "../../wire";

export const folders = wire("FoldersState", { revision: 1, folders: [ { id: "folder-active", projectId: WORLD.demo[0].id, name: "Active work", collapsed: false, sort: 0, sessionIds: ["session-3"] }, { id: "folder-review", projectId: WORLD.demo[0].id, name: "Review", collapsed: false, sort: 1, sessionIds: ["session-6", "session-9"] } ] });
