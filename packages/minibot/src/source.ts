import type { MinibotState } from "./state";
import type { RoutineState, Attachment } from "./types";
export type Scenario =
  | "long-values"
  | "populated"
  | "empty"
  | "loading"
  | "error"
  | "permission-denied"
  | "needs-you"
  | "working"
  | "caught-up"
  | "connecting"
  | "first-run"
  | "offline";
export const SCENARIOS: readonly Scenario[] = [
  "long-values",
  "populated",
  "empty",
  "loading",
  "error",
  "permission-denied",
  "needs-you",
  "working",
  "caught-up",
  "connecting",
  "first-run",
  "offline",
];
export type Connection =
  | { kind: "connecting"; step: "reach" | "load" }
  | { kind: "online" }
  | { kind: "offline" };
export type Release = "pending" | "running" | "done" | "denied" | "stopped";
export type Action =
  | { type: "allow"; always: boolean }
  | { type: "deny" }
  | { type: "stop" }
  | { type: "send"; text: string; taskId?: string; attachments?: Attachment[] }
  | { type: "toggle-file-undo" }
  | { type: "answer"; taskId: string; choice: string }
  | { type: "retry" }
  | { type: "new-task"; text: string; withContext: boolean }
  | { type: "archive-task"; taskId: string }
  | { type: "restore"; chatId: string }
  | { type: "delete-archived"; chatId: string }
  | { type: "delete-all-archived" }
  | { type: "fresh-thread" }
  | { type: "restore-main"; archiveId: string }
  | { type: "connector-add"; url: string }
  | { type: "device-pair"; code: string }
  | { type: "clear-form-error"; form: "connector" | "pair" | "ssh" }
  | { type: "mini"; patch: Partial<MinibotState["mini"]> }
  | { type: "memory-learn"; on: boolean }
  | { type: "memory-add"; text: string }
  | { type: "memory-edit"; id: string; text: string }
  | { type: "memory-forget"; id: string }
  | { type: "memory-forget-all" }
  | { type: "suggestion"; keep: boolean }
  | { type: "routine"; id: string; patch: Partial<RoutineState> }
  | { type: "routine-delete"; id: string }
  | { type: "routine-run"; id: string }
  | { type: "connector"; id: string; allowed: boolean }
  | { type: "plugin"; id: string; on: boolean }
  | { type: "approval"; id: string; value: "Ask me" | "Allow" }
  | { type: "revoke"; id: string }
  | { type: "chats"; patch: Partial<Omit<MinibotState["chats"], "archived">> }
  | { type: "notifications"; patch: Partial<MinibotState["notifications"]> }
  | { type: "engine"; patch: Partial<Omit<MinibotState["engine"], "accounts">> }
  | { type: "machine-reconnect"; id: string }
  | { type: "machine-remove"; id: string }
  | { type: "machine-add"; address: string }
  | { type: "machines"; patch: { thisName?: string; autoUpdate?: boolean } }
  | { type: "device-revoke"; id: string }
  | { type: "devices"; patch: { thisName?: string } };

export interface MinibotSource {
  getState(): MinibotState;
  subscribe(listener: () => void): () => void;
  dispatch(action: Action): void;
  dispose(): void;
}
export type Scheduler = { after(ms: number, run: () => void): () => void };
