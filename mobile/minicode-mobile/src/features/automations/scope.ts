import type { HostProject } from '@minicode/protocol';
import { listFailureText } from '../../app/failure';
import type { LoadState } from '../../app/types';
import type { MachineKey } from '../../data/machines';
import { useIndexValue, useSessionIndex } from '../../data/sessionIndex';


/**
 * The projects an automation on `machine` can point at: that machine's own, from the same index
 * Home reads (D81); they stay while it reconnects (D53).
 */
export function useProjectsOn(machine: MachineKey): LoadState<readonly HostProject[]> {
  const index = useSessionIndex(machine);
  const status = useIndexValue(index, current => current.getStatus());
  const projects = useIndexValue(index, current => current.getProjects());
  return status.error && !status.loaded ? { kind: 'error', message: listFailureText(status.error) } : status.loaded || projects.length ? { kind: 'ready', data: projects } : { kind: 'loading' };
}
