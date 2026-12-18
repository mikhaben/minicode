import { BACKGROUND_TASK_SAMPLES } from '@minicode/minibot/demo';
import { HostError, type SubscriptionHandlers } from '@minicode/host';
import type { Block, CommandReceipt, HostSession, HostSessionSummary } from '@minicode/protocol';

export const BACKGROUND_STATES = ['commands', 'mixed', 'duplicates', 'empty', 'pi', 'offline', 'output-error', 'refused', 'held'] as const;
export type BackgroundState = typeof BACKGROUND_STATES[number] | 'opencode';

export function backgroundOverlay(kind: BackgroundState, homeId: string, projectId: string) {
  const id = kind === 'duplicates' ? 'equal-titles' : kind === 'pi' ? 'pi-agents' : kind === 'opencode' ? 'kept-opencode' : kind === 'mixed' || kind === 'empty' ? kind : 'command-only';
  let value = structuredClone(BACKGROUND_TASK_SAMPLES.find(sample => sample.id === id)!.value);
  value = { ...value, projectId, session: { ...value.session, id: homeId } };
  const listeners = new Set<() => void>();
  let held: (() => void) | undefined, revision = 1;
  const changed = () => { value = { ...value, revision: ++revision }; for (const fn of [...listeners]) fn(); };
  const row = (): HostSessionSummary => ({ id: homeId, projectId, title: 'Mini', cwd: value.session.cwd, harness: value.session.harness, model: value.session.model, modelSettings: {}, runtimeMode: 'supervised', createdAt: 0, updatedAt: revision, status: value.status, revision, needsInput: false, archived: false, backgroundTasks: value.session.backgroundTasks?.length, backgroundAgents: value.session.backgroundAgents });
  function subscribe(topic: string, params: unknown, handlers: unknown) {
    const input = params as { sessionId?: string; projectId?: string; view?: string };
    if (!((topic === 'session' || topic === 'agents.watching') && input.sessionId === homeId) && !(topic === 'sessions.list' && input.projectId === projectId)) return undefined;
    const sink = handlers as SubscriptionHandlers<'session'>;
    let closed = false;
    const send = () => {
      if (closed) return;
      if (topic === 'session' && input.view !== 'chat' && kind === 'output-error') { sink.end?.('forbidden'); return; }
      const projected = input.view !== 'chat' ? value : { ...value, session: { ...value.session, blocks: value.session.blocks?.map(block => block.role === 'tool' ? { ...block, detail: undefined, preview: block.preview ? { ...block.preview, output: undefined } : undefined } : block) } };
      (sink as unknown as { snapshot(value: unknown, cursor: string): void }).snapshot(topic === 'session' ? { kind: 'snapshot', value: projected } : topic === 'agents.watching' ? { sessions: [] } : [row()], String(revision));
    };
    listeners.add(send); queueMicrotask(send);
    return { close() { closed = true; listeners.delete(send); }, restart: send, input() {} };
  }
  function complete(wake = false) {
    value = { ...value, status: 'idle', session: { ...value.session, busy: false, backgroundTasks: [], backgroundAgents: 0, blocks: value.session.blocks?.map(block => block.role === 'tool' ? { ...block, status: 'completed' } : block) } };
    if (wake) value.session.blocks = [...value.session.blocks ?? [], ...structuredClone(BACKGROUND_TASK_SAMPLES.find(sample => sample.id === 'wake')!.value.session.blocks!.slice(-2))];
    changed();
  }
  function call(method: string, params: unknown, commandId: string = crypto.randomUUID()): Promise<CommandReceipt> | undefined {
    if (method !== 'sessions.cancel' || (params as { sessionId?: string }).sessionId !== homeId) return undefined;
    if (kind === 'refused') throw new HostError('Synthetic backend refused to stop this work', { wire: { code: 'conflict', message: 'Synthetic backend refused to stop this work', retryable: false, uncertain: false } });
    const receipt = () => ({ commandId, sessionId: homeId, revision });
    if (kind === 'held') return new Promise(resolve => { held = () => { resolve(receipt()); held = undefined; }; });
    if (kind !== 'opencode') complete();
    return Promise.resolve(receipt());
  }
  return { subscribe, call, complete, release() { held?.(); }, snapshot: () => value, replace(next: HostSession) { value = next; changed(); },
    longTitle() { const sample = structuredClone(BACKGROUND_TASK_SAMPLES.find(item => item.id === 'long-title')!.value); value = { ...sample, projectId, session: { ...sample.session, id: homeId } }; changed(); },
    append(blocks: Block[]) { value = { ...value, session: { ...value.session, blocks: [...blocks, ...value.session.blocks ?? []] } }; changed(); } };
}
