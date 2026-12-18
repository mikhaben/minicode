import { useMemo } from 'react';
import type { Note } from '@minicode/protocol';
import type { MachineKey } from '../../data/machines';
import { refreshNotes, useNotesFeed } from './feed';


/** A note for the whole machine: it has no scope, or the machine scope. */
export function isMachineNote(note: Pick<Note, 'scope'>): boolean {
  return !note.scope || note.scope.kind === 'machine';
}
/** What the project filter shows: the machine's notes plus that project's (D10). */
export function noteInProject(note: Pick<Note, 'scope'>, projectId: string): boolean {
  return isMachineNote(note) || (note.scope?.kind === 'project' && note.scope.projectId === projectId);
}

export type NotesList = { notes: readonly Note[]; all: readonly Note[]; loaded: boolean; error?: string; reload: () => void };

/** The selected machine's notes, newest first: `notes` is one project's when `projectId` is given, `all` is every note on the machine. */
export function useNotes(machineKey: MachineKey, projectId?: string): NotesList {
  const { notes, loaded, error } = useNotesFeed(machineKey);
  const shown = useMemo(() => projectId === undefined ? notes : notes.filter(note => noteInProject(note, projectId)), [notes, projectId]);
  return { notes: shown, all: notes, loaded, ...(error === undefined ? {} : { error }), reload: () => { void refreshNotes(machineKey); } };
}

/** One note of the selected machine, from the same shared list as the notes page. */
export function useNote(machineKey: MachineKey, noteId: string): { note?: Note; loaded: boolean; error?: string; reload: () => void } {
  const { notes, loaded, error, reload } = useNotes(machineKey);
  const note = useMemo(() => notes.find(item => item.id === noteId), [notes, noteId]);
  return { ...(note ? { note } : {}), loaded, ...(error === undefined ? {} : { error }), reload };
}
