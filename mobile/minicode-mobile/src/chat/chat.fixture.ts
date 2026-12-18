import 'expo';
import '../app/runtime';
import { fireEvent, screen } from '@testing-library/react-native';
import { createMockHost } from '@minicode/host/mock';
import type { HostSession } from '@minicode/protocol';
import { launchChat, type ChatWorld } from '../testing/chatWorld';
import { settle, showWholeTranscript } from '../testing/home';

export type Mock = ReturnType<typeof createMockHost>;
export const CWD = '/Users/demo/code/minicode';
/** A session the mock does not have, served by the test: a settled turn with metrics, then a reply streaming in three paragraphs. */
export function crafted(): HostSession {
  return {
    app: 'minicode', projectId: 'project-minicode', revision: 1, createdAt: 0, updatedAt: 0, status: 'running', runId: 'run-2',
    session: {
      id: 'crafted', cwd: CWD, harness: 'claude', model: 'claude:opus-5-5', modelSettings: {}, runtimeMode: 'supervised', title: 'Crafted chat', busy: true,
      branch: 'ui/polish', automationId: 'daily-review', context: { used: 71000, window: 200000 },
      blocks: [
        { id: 'ask-1', role: 'user', text: 'First ask', turn: { runId: 'run-1', state: 'settled' }, startedAt: 1000, durationMs: 42000, turnMetrics: { cacheHitPercent: 86, inputTokens: 10, outputTokens: 1800, cacheReadTokens: 160300 } },
        { id: 'reply-1', role: 'assistant', text: 'Old reply one.\n\nOld reply two.' },
        { id: 'ask-2', role: 'user', text: 'Second ask', turn: { runId: 'run-2', state: 'running' }, startedAt: 50000 },
        { id: 'reply-2', role: 'assistant', text: 'Para one.\n\nPara two.\n\nGrowing', streaming: true },
      ],
    },
  };
}

/** The demo daemon with the crafted session served by the test. */
export const launch = () => launchChat({ crafted });
export type World = ChatWorld;
export async function openRow(world: World, name: string) {
  await fireEvent.press(screen.getByRole('button', { name: new RegExp(`^${name}, `) }));
  await settle(world.scheduler);
  await showWholeTranscript();
}
export async function openCrafted(world: World) { await world.openChat('crafted'); }
export const runOf = async (source: Mock, projectId: string, sessionId: string) => (await source.call('sessions.list', { projectId })).find(item => item.id === sessionId)!.runId!;
