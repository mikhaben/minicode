import type { AutomationMention, FilePreviewFile } from '@minicode/core';
import type { SettingsPageName } from '../screens/SettingsScreen';
import { prefsSnapshot } from '../data/prefs';

export type LoadState<T> =
  | { kind: 'loading' }
  | { kind: 'ready'; data: T }
  | { kind: 'error'; message: string; previous?: T };

export function retained<T>(state: LoadState<T>): T | undefined {
  return state.kind === 'ready' ? state.data : state.kind === 'error' ? state.previous : undefined;
}

export function errorMessage(error: unknown): string {
  return withMachineNames(error instanceof Error ? error.message : String(error));
}

export function withMachineNames(text: string): string {
  const names = new Map(prefsSnapshot().prefs.machines.map(machine => [machine.environmentId, machine.name]));
  if (!names.size) return text;
  return text.replace(/(Environment )?([\w-]+)/g, (match, _environment: string | undefined, id: string) => names.get(id) ?? match);
}

/**
 * The stack's routes (D03 as amended by D63). A route that shows or saves machine-owned data names
 * its `machine` (an environment id, part 3 I-D2), so a mounted screen never reads a picker or a
 * selection to decide where to save (root E40).
 */
export type Routes = {
  Home: undefined;
  /** A file's read-only preview. */
  File: { machine: string; file: FilePreviewFile };
  /** `blockId` is the message to scroll to, from a note's source; without `projectId` the chat resolves it (D63). */
  Chat: { machine: string; sessionId: string; projectId?: string; blockId?: string };
  /** A native agent by its stable id, or a tool-only run by its block id, in `sessionId`. */
  Run: { machine: string; sessionId: string; runId: string };
  NewSession: { machine: string; projectId?: string; prefill?: { text: string; automations?: AutomationMention[] } };
  Settings: undefined;
  SettingsPage: { page: SettingsPageName };
  /** Settings › Accounts on the machine `machine` (part 3 I3.3). */
  Accounts: { machine: string };
  /** `machineId` is the machine's environment id. */
  Machine: { machineId: string };
  /** The live load of the machine `machineId` names (machine monitor D09). */
  MachineMonitor: { machineId: string };
  /** This iPhone's history with the machine `machineId` names (D118). */
  MachineHistory: { machineId: string };
  Archived: undefined;
  /** One project of the machine `machine` (Settings → Projects). */
  Project: { machine: string; projectId: string };
  Notes: undefined;
  /** `create` opens a note that does not exist yet, in `projectId` when the list had one selected. */
  Note: { machine: string; noteId: string; edit?: boolean; create?: { projectId?: string } };
  /** Edits `objectiveId` of a session, or the objective at `index` of a new session's draft; neither adds one. */
  Objective: { machine: string } & ({ sessionId: string; objectiveId?: string } | { draft: string; index?: number });
  /** `connect` pairs the saved machine `machine` (its environment id) again into its entry. */
  Pair: { mode: 'add' } | { mode: 'connect'; machine: string };
  Automations: undefined;
  Automation: { machine: string; id: string };
  AutomationRuns: { machine: string; id: string };
  Jobs: { machine?: string };
  JobDetail: { machine: string; jobId: string };
};
