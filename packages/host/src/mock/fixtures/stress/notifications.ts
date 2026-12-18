import { wire } from "../../wire";
import { WORLD } from "../../world";
export const rows = [wire("Notification", { id: "stress-finished", kind: "finished", category: "agentFinished", sessionId: "session-rich", projectId: `local:${WORLD.stress[0]!.cwd}`, title: "Review interrupted by a provider failure", body: "The turn failed. Open the session to review its error.", createdAt: 1791374400000 })];
