import { composeToolTitle, editVerb, isExecuteTool, isWeakToolTitle } from './toolCalls';
import { displayPath } from './paths';
import { isKnownBlock, type Block, type HostSession, type SessionCancelParams, type ToolPreview } from '@minicode/protocol';
import type { TurnRequest, UserMessageBlock } from './sessionTurns';
import { stopAllWork, type StopAllWork } from './agents';

export type ComposerStopScope = { kind: 'foreground' } | { kind: 'idle-all'; work: StopAllWork } | { kind: 'none' };
export function composerStopScope(
  session: Parameters<typeof stopAllWork>[0] & { busy?: boolean; backend?: { sessionId?: string } },
  descendants: Parameters<typeof stopAllWork>[1],
): ComposerStopScope {
  if (session.busy) return { kind: 'foreground' };
  if (!session.backend?.sessionId) return { kind: 'none' };
  const work = stopAllWork(session, descendants);
  return work.agents.length + work.commands.length + work.kept.length ? { kind: 'idle-all', work } : { kind: 'none' };
}

type Approval = TurnRequest & { kind: 'approval' };

export function approvalCommand(tool: { preview?: ToolPreview | null; detail?: string | null; kind?: string | null; title?: string | null }): string | undefined {
  if (tool.preview?.command != null) return tool.preview.command;
  const shell = tool.preview?.kind === 'shell' || isExecuteTool(tool.kind ?? undefined, tool.title ?? undefined);
  return shell ? tool.detail?.trim() || undefined : undefined;
}
/**
 * The approval a block asks for, titled as the desktop's approval card titles it (core
 * `composeToolTitle` with the session's folder): "Edit src/x.ts", an MCP tool's name, a plan. The
 * desktop shows an edit's file in its diff, which the phone leaves out (D85), so a write whose
 * title names no file takes its verb and path as the desktop's tool rows do (core `editVerb`). Only
 * a shell command keeps its full text, in `command`.
 */
export function approvalRequest(block: Block, runId: string | undefined, cwd: string): Approval | undefined {
  if (!isKnownBlock(block)) return undefined;
  const run = runId ? { runId } : {};
  if (block.role === 'approval') return { kind: 'approval', requestId: block.requestId, ...run, title: block.text, ...(block.decided ? { decided: block.decided } : {}) };
  if (block.role !== 'tool' || !block.approval) return undefined;
  const preview = block.preview ?? undefined;
  const path = preview?.path ? displayPath(preview.path, cwd) : preview?.fileName ?? undefined;
  const composed = composeToolTitle({ kind: block.kind ?? undefined, title: block.title, path, query: preview?.query ?? undefined, previewKind: preview?.kind, cwd }) || block.title;
  const title = path && preview?.kind === 'write' && isWeakToolTitle(composed) ? `${editVerb(composed)} ${path}` : composed;
  const command = approvalCommand(block);
  return { kind: 'approval', requestId: block.approval.requestId, ...run, title, ...(command !== undefined ? { command } : {}), ...(block.approval.decided ? { decided: block.approval.decided } : {}) };
}

function activeRunUser(value: HostSession): UserMessageBlock | undefined {
  const runId = value.runId;
  if (value.status !== 'running' || !runId) return;
  const blocks = value.session.blocks ?? [];
  for (let index = blocks.length - 1; index >= 0; index--) {
    const block = blocks[index]!;
    if (!isKnownBlock(block) || block.role !== 'user' || block.turn?.runId !== runId) continue;
    const state = block.turn.state;
    return state === 'submitted' || state === 'running' ? block : undefined;
  }
  return undefined;
}

export function activeRun(value: HostSession): string | undefined {
  return activeRunUser(value)?.turn?.runId;
}
/**
 * What a Stop sends: with `all`, Stop all, the session's work and its agents' (backend D283); else
 * its running turn by run id, so a turn that already settled is never cancelled again; while it is
 * idle, its background work (backend W24); otherwise nothing.
 */
export function planCancel(session: HostSession, all: boolean): SessionCancelParams | undefined {
  const sessionId = session.session.id;
  if (all) return { sessionId, agents: true };
  const runId = activeRun(session);
  if (runId) return { sessionId, runId };
  if (session.status !== 'running' && session.session.backgroundTasks?.length) return { sessionId };
  return undefined;
}
/** The harness the running turn started on; a switch since then waits for it (D243). */
export function runningTurnHarness(value: HostSession): string | undefined {
  return activeRunUser(value)?.turnModel?.harness;
}
export function approvals(value: HostSession): Approval[] {
  let runId: string | undefined;
  const requests: Approval[] = [];
  for (const block of (value.session.blocks ?? []).filter(isKnownBlock)) {
    if (block.role === 'user' && block.turn) runId = block.turn.runId;
    const request = approvalRequest(block, runId, value.session.cwd);
    if (request && !request.decided) requests.push(request);
  }
  return requests;
}

/** What the session's running turn waits on: its undecided approvals, then its question. None when no turn runs. */
export function waitingRequests(value: HostSession): TurnRequest[] {
  const runId = activeRun(value);
  if (!runId) return [];
  const requests: TurnRequest[] = approvals(value).filter(request => request.runId === runId);
  if (value.session.pendingQuestion) requests.push({ kind: 'question', runId, question: value.session.pendingQuestion });
  return requests;
}
