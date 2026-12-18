import { agentRowStatus, type AgentRowStatus, type AgentStatusFields } from "./agentRows";
import { backgroundWaitStatus, backgroundWorkOf, workStatus, type BackgroundWork, type WorkStatus } from "./workStatus";

export type FollowedAgentStatus = { turn?: WorkStatus; background?: BackgroundWork };
export type AgentLiveStatus = { state: AgentRowStatus; work: WorkStatus };

/** The row owns lifecycle; a followed session supplies only the current work's words. */
export function agentLiveStatus(row: AgentStatusFields, followed?: FollowedAgentStatus): AgentLiveStatus {
  const state = agentRowStatus(row);
  const still = (key: string, label: string): WorkStatus => ({ key, label, live: false, wave: false });
  let work: WorkStatus;
  switch (state.kind) {
    case "running": work = followed?.turn ? { ...followed.turn, live: true } : workStatus([], { live: true }); break;
    case "background": work = backgroundWaitStatus(followed?.background ?? backgroundWorkOf(row)!); break;
    case "waiting": work = still("needs", state.label); break;
    case "sending": work = still("sending", state.label); break;
    case "ended": work = still(state.outcome, state.label); break;
    case "sub": work = still("sub", state.label); break;
    case "none": work = still("idle", ""); break;
  }
  return { state, work };
}
