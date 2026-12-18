import { useMemo } from 'react';
import { noteSourceMap } from '@minicode/core';
import type { MachineKey } from '../../data/machines';
import { useNotesFeed } from './feed';


/**
 * The notes saved from `sessionId`'s messages, as note ids by message block id (D10, D78), read
 * from the machine and refreshed whenever any client writes a note (`notes.revision`).
 */
export function useNoteSources(machineKey: MachineKey, sessionId: string): Map<string, string> {
  const { notes } = useNotesFeed(machineKey, sessionId);
  return useMemo(() => noteSourceMap(notes), [notes]);
}
