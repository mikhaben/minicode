import { type HostProject } from '@minicode/protocol';
import { useIndexValue, useSessionIndex } from './sessionIndex';
import type { MachineKey } from './machines';


/** The projects the user added on a machine, from the same index home reads (kept while it reconnects). */
export function useMachineProjects(machine: MachineKey): readonly HostProject[] {
  const index = useSessionIndex(machine);
  return useIndexValue(index, current => current.getListedProjects());
}
