import { useCallback, useMemo, useRef, useSyncExternalStore } from 'react';
import { createJobsFeed, type JobsFeed, type JobsFeedState } from '@minicode/client/jobs';
import { sessionJobs, type SessionJob } from '@minicode/core/jobs';
import { host } from '@minicode/host';
import { machineSubscribe } from '../app/hostRuntime';
import { useAgentMembers } from './agents';
import { useSavedMachines } from './machineList';
import type { MachineKey } from './machines';

const EMPTY_FEED_STATE: JobsFeedState = { remoteAgents: [], loaded: false };
const NO_SESSIONS: readonly string[] = [];

const activeFeeds = new Map<MachineKey, { feed: JobsFeed; refs: number }>();

function subscribeJobs(machine: MachineKey, listener: () => void): () => void {
  const entry = activeFeeds.get(machine) ?? { feed: createJobsFeed(host, { subscribe: machineSubscribe }, machine), refs: 0 };
  activeFeeds.set(machine, entry);
  entry.refs += 1;
  const off = entry.feed.subscribe(listener);
  return () => {
    off();
    entry.refs -= 1;
    if (entry.refs <= 0 && activeFeeds.get(machine) === entry) {
      entry.feed.dispose();
      activeFeeds.delete(machine);
    }
  };
}

const readJobs = (machine: MachineKey): JobsFeedState => jobsFeed(machine)?.getSnapshot() ?? EMPTY_FEED_STATE;

export function jobsFeed(machine: MachineKey): JobsFeed | undefined {
  return activeFeeds.get(machine)?.feed;
}

export function useJobsFeed(machine: MachineKey): JobsFeedState {
  return useSyncExternalStore(
    useCallback(listener => subscribeJobs(machine, listener), [machine]),
    () => readJobs(machine),
  );
}

export type MachineJob = SessionJob & { machine: MachineKey };
type JobCounts = { active: number; total: number };

function remoteAgentNames(machine: MachineKey, sessionId: string, names: ReadonlyMap<string, string>, paired: ReadonlySet<MachineKey>) {
  const byMachine = new Map<MachineKey, Map<string, string>>();
  for (const child of readJobs(machine).remoteAgents) {
    if (child.offline || !child.remoteSessionId || child.remoteEnv === machine || !paired.has(child.remoteEnv)) continue;
    if (child.parentSessionId !== sessionId && !names.has(child.parentSessionId)) continue;
    byMachine.set(child.remoteEnv, (byMachine.get(child.remoteEnv) ?? new Map<string, string>()).set(child.remoteSessionId, child.title));
  }
  return byMachine;
}

function useSelectedSessionJobs<T>(machine: MachineKey, sessionId: string, select: (jobs: readonly MachineJob[]) => T, same: (a: T, b: T) => boolean): T {
  const { agents } = useAgentMembers(machine, sessionId, NO_SESSIONS);
  const saved = useSavedMachines();
  const names = useMemo(() => new Map(agents.map(row => [row.id, row.title])), [agents]);
  const paired = useMemo(() => new Set(saved.map(item => item.environmentId)), [saved]);
  const remoteKey = useSyncExternalStore(
    useCallback(listener => subscribeJobs(machine, listener), [machine]),
    () => [...remoteAgentNames(machine, sessionId, names, paired).keys()].join('\n'),
  );
  const last = useRef<{ value: T } | null>(null);
  return useSyncExternalStore(
    useCallback(listener => {
      const offs = [machine, ...remoteKey ? remoteKey.split('\n') : []].map(key => subscribeJobs(key, listener));
      return () => offs.forEach(off => off());
    }, [machine, remoteKey]),
    () => {
      const next = select(sessionJobs([
        { machine, active: readJobs(machine).active, names, sessionId },
        ...[...remoteAgentNames(machine, sessionId, names, paired)].map(([remote, remoteNames]) => ({ machine: remote, active: readJobs(remote).active, names: remoteNames })),
      ]));
      if (!last.current || !same(last.current.value, next)) last.current = { value: next };
      return last.current.value;
    },
  );
}

const allJobs = (jobs: readonly MachineJob[]) => jobs;
const sameJobs = (a: readonly MachineJob[], b: readonly MachineJob[]) =>
  a.length === b.length && a.every((row, index) => row.job === b[index]!.job && row.machine === b[index]!.machine && row.agent === b[index]!.agent && row.offline === b[index]!.offline);

export function useSessionJobs(machine: MachineKey, sessionId: string): readonly MachineJob[] {
  return useSelectedSessionJobs(machine, sessionId, allJobs, sameJobs);
}

const countJobs = (jobs: readonly MachineJob[]): JobCounts => ({ active: jobs.filter(({ job }) => job.status !== 'ended').length, total: jobs.length });
const sameCounts = (a: JobCounts, b: JobCounts) => a.active === b.active && a.total === b.total;

export function useSessionJobCounts(machine: MachineKey, sessionId: string): JobCounts {
  return useSelectedSessionJobs(machine, sessionId, countJobs, sameCounts);
}
