import type { MachineKey } from '../data/machines';
import { openSheet } from '../sheets/sheetContext';

/**
 * Add a project's machine step (mockup "Add a project: machine"): with two or more machines, a
 * sheet titled "Add a project" lists them, unreachable ones greyed with their status; with one,
 * that machine. New session skips it, because its machine is already chosen.
 */
export async function addProjectMachine(current: MachineKey, machineCount: number): Promise<MachineKey | undefined> {
  if (machineCount < 2) return current;
  return openSheet('machine-pick', { selected: current, title: 'Add a project', connected: true });
}
