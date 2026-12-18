import { wire } from "../../wire";
import { WORLD } from "../../world";
export const rows = [wire("Notification", { id: "demo-question", kind: "question", category: "agentInput", sessionId: "session-rich", projectId: `local:${WORLD.demo[0]!.cwd}`, title: "Sidebar behavior", body: "Which spacing should we use?", createdAt: 1791374400000 })];
