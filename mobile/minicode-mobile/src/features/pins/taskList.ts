import { latestTaskList, type TaskList } from '@minicode/core';
import { retained } from '../../app/types';
import type { MachineKey } from '../../data/machines';
import { useSessionSelector, type SessionState } from '../../data/sessionStore';
import { jsonEqual } from '../../data/storeKit';


const readTaskList = (state: SessionState): TaskList | undefined => latestTaskList(retained(state)?.session.blocks ?? []);

export function useSessionTaskList(machineKey: MachineKey, sessionId: string): TaskList | undefined {
  return useSessionSelector(machineKey, sessionId, readTaskList, jsonEqual);
}
