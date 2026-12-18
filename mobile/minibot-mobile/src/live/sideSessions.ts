import { useEffect, useState, useSyncExternalStore } from 'react';
import type { SessionRef } from '@minicode/client';
import { listFailureCopy } from '@minicode/minibot';
import type { HostSessionSummary } from '@minicode/protocol';
import { useRuntime } from './runtime';

export type SideSession = { target: SessionRef; row: HostSessionSummary; machine: string; online: boolean };
/** The machines' root sessions besides the home; mounted word rows own their live follows. */
export function useSideSessions(main?: SessionRef | null) {
  const runtime = useRuntime();
  const known = useSyncExternalStore(runtime.machineList.subscribe, runtime.machineList.getSnapshot);
  const [state, setState] = useState<{ rows: SideSession[]; loading: boolean; errors: string[] }>({ rows: [], loading: true, errors: [] });
  useEffect(() => {
    const held = known.machines.map(machine => ({ machine, lease: runtime.source.client.indexes.acquire(machine.environmentId) }));
    const refresh = () => {
      const rows: SideSession[] = [], errors: string[] = known.error ? [known.error] : [];
      let loading = false;
      for (const { machine, lease } of held) {
        const index = lease.getSnapshot();
        loading ||= !index.loaded;
        if (index.error) { const copy = listFailureCopy(index.error, machine.name); errors.push(`${copy.title}. ${copy.detail}`); }
        for (const row of index.rows) if (!row.archived && !row.parentSessionId && !(main?.environmentId === machine.environmentId && main.sessionId === row.id)) rows.push({
          target: { environmentId: machine.environmentId, sessionId: row.id }, row, machine: machine.name,
          online: runtime.machines.status(machine.environmentId).kind === 'open',
        });
      }
      setState({ rows, loading, errors });
    };
    const stops = held.flatMap(({ machine, lease }) => [lease.subscribe(refresh), runtime.machines.subscribeStatus(machine.environmentId, refresh)]);
    refresh();
    return () => { stops.forEach(stop => stop()); held.forEach(({ lease }) => lease.release()); };
  }, [runtime, known.machines, known.error, main]);
  return state;
}
