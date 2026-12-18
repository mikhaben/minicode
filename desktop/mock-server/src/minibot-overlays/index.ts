import type { MockWorldHome, MockWorldOverlay } from '@minicode/minibot/mockWorld';
import { agentStatusOverlay, AGENT_STATUS_STATES, type AgentStatusState } from './agentStatus';
import { backgroundOverlay, BACKGROUND_STATES, type BackgroundState } from './backgroundTasks';
import { subagentOverlay, type SubagentSampleKind } from './subagents';

export { agentStatusOverlay, AGENT_STATUS_STATES, createAgentStatusSample, type AgentStatusState } from './agentStatus';
export { backgroundOverlay, BACKGROUND_STATES, type BackgroundState } from './backgroundTasks';
export { subagentOverlay, type SubagentSampleKind } from './subagents';

export const MINIBOT_OVERLAY_STATES = [
  'background', 'subagents', 'subagents-idle', 'subagents-many', 'subagents-none',
  ...AGENT_STATUS_STATES.map(kind => `agent-status-${kind}` as const),
  ...BACKGROUND_STATES.map(kind => `background-${kind}` as const),
] as const;

export type MinibotOverlay = { overlay: MockWorldOverlay; background?: ReturnType<typeof backgroundOverlay> };

export function minibotOverlay(state: string, home: MockWorldHome): MinibotOverlay {
  if (state.startsWith('background')) {
    const background = backgroundOverlay((state === 'background' ? 'opencode' : state.slice('background-'.length)) as BackgroundState, home.sessionId, home.projectId);
    return { overlay: background, background };
  }
  if (state.startsWith('agent-status-')) return { overlay: agentStatusOverlay(state.slice('agent-status-'.length) as AgentStatusState, home.sessionId, home.projectId) };
  return { overlay: subagentOverlay((state.slice('subagents'.length + 1) || 'few') as SubagentSampleKind, home.sessionId, home.projectId) };
}
