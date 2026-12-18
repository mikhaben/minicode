import { useEffect, useMemo, useRef, useState } from 'react';
import { resolveModelAvailability } from '@minicode/core';
import { switchQuestion, type HomeAgent } from '@minicode/minibot';
import type { MinibotProfile } from '@minicode/protocol';
import { liveModals } from '../modals/modals';
import { useMachineAgents } from './agent';
import { useLease, useRuntime } from './runtime';

const message = (error: unknown) => error instanceof Error ? error.message : String(error);

/**
 * Session `sessionId`'s agent and the change Settings › Engine and the composer's model chip make to it (D-ENGINE):
 * it applies from the next turn, and another harness asks first. `profile` marks the home, which a switch retitles
 * "<harness> · <title>", so the bot's name is set again after one.
 */
export function useSessionAgent(environmentId: string, sessionId: string, profile?: MinibotProfile) {
  const runtime = useRuntime();
  const index = useLease(useMemo(() => runtime.source.client.indexes.acquire(environmentId), [runtime, environmentId]));
  const row = index.rows.find(item => item.id === sessionId);
  const agents = useMachineAgents(environmentId, row?.projectId);
  const current = useRef(agents);
  useEffect(() => { current.current = agents; }, [agents]);
  const [busy, setBusy] = useState(false), [error, setError] = useState<string>();
  const operation = `engine:${environmentId}:${sessionId}`;
  async function apply(next: HomeAgent | undefined) {
    if (!next || !row || busy) return;
    const switching = next.harness !== row.harness, asked = switchQuestion(next.harness, profile?.name);
    if (switching && !await liveModals.openUntilClosed('confirm', { ...asked, yes: 'Switch' })) return;
    const facts = current.current?.available;
    if (!facts || !resolveModelAvailability({ ...facts, selection: { kind: 'bound', harness: row.harness } }).models[next.harness]?.some(model => model.id === next.model)) return;
    setBusy(true); setError(undefined);
    try {
      const result = await runtime.source.client.commands.execute(operation, environmentId, 'sessions.configure', { sessionId, ...next, runtimeMode: row.runtimeMode });
      if (result.kind === 'accepted' && switching && profile) await runtime.source.updateProfile(environmentId, { name: profile.name });
    } catch (failure) { setError(message(failure)); } finally { setBusy(false); }
  }
  return { agents, row, busy, error, operation, apply };
}
