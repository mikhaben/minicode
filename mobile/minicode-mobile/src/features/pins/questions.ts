import { useMemo } from 'react';
import { chainLabel, sessionPinGroups } from '@minicode/core';
import type { SessionNote } from '@minicode/protocol';
import { useAgentMembers } from '../../data/agents';
import type { MachineKey } from '../../data/machines';
import { useAskedNotes, usePinsFeed, type PinsState } from './feed';

export type WaitingQuestion = { note: SessionNote; from?: string };
export type SessionQuestions = { waiting: readonly WaitingQuestion[]; closed: readonly SessionNote[] };

const NO_EXTRA: readonly string[] = [];
const notesOf = (state: PinsState) => state.notes;

export function useSessionQuestions(machineKey: MachineKey, sessionId: string): SessionQuestions {
  const own = usePinsFeed(machineKey, sessionId, notesOf);
  const { agents } = useAgentMembers(machineKey, sessionId, NO_EXTRA);
  const asked = useAskedNotes(machineKey, agents.flatMap(row => row.openAsk == null ? [] : [row.id]));
  return useMemo(() => {
    const { closed } = sessionPinGroups(own);
    const waiting = sessionPinGroups([...own, ...asked]).waiting
      .map(note => note.sessionId === sessionId ? { note } : { note, from: chainLabel(agents, sessionId, note.sessionId) });
    return { waiting, closed };
  }, [own, asked, agents, sessionId]);
}
