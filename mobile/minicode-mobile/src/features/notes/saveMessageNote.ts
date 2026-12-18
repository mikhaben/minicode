import { host, HostError } from '@minicode/host';
import { listNotes, noteSourceMap, noteTitle, sessionDisplayTitle, upsertNote, deleteNote, type HarnessId } from '@minicode/core';
import type { HostSessionSummary } from '@minicode/protocol';
import { errorMessage } from '../../app/types';
import type { MachineKey } from '../../data/machines';
import { toast } from '../../ui/Toast';
import { refreshNotes } from './feed';


/** What a note records of the session a message came from. */
export type MessageNoteSession = Pick<HostSessionSummary, 'id' | 'title' | 'harness' | 'cwd' | 'projectId'>;

/** The note another client already saved from this message, found after the backend refused a second one. */
async function takenBy(error: unknown, env: MachineKey, sessionId: string, blockId: string): Promise<string | undefined> {
  if (!(error instanceof HostError) || error.wire?.reason !== 'note_source_taken') return undefined;
  return noteSourceMap(await listNotes(host, { env, sourceSessionId: sessionId })).get(blockId);
}

/**
 * Saves a message as a note tied to its session and block (D10), scoped to the session's project.
 * Resolves to the note's id; a message another client saved first resolves to that note. A refusal
 * shows as a toast and resolves undefined.
 */
export async function saveMessageNote({ machineKey, session, blockId, text }: {
  machineKey: MachineKey; session: MessageNoteSession; blockId: string; text: string;
}): Promise<string | undefined> {
  const shown = sessionDisplayTitle(session.title, session.harness as HarnessId);
  try {
    let noteId: string;
    try {
      const saved = await upsertNote(host, {
        id: crypto.randomUUID(), title: shown && shown !== 'New session' ? shown : noteTitle(text), body: text,
        sourceSessionId: session.id, sourceBlockId: blockId, sourceCwd: session.cwd, scope: { kind: 'project', projectId: session.projectId },
      }, { env: machineKey });
      noteId = saved.id;
    } catch (error) {
      const existing = await takenBy(error, machineKey, session.id, blockId);
      if (existing === undefined) throw error;
      noteId = existing;
    }
    await refreshNotes(machineKey);
    toast({ text: 'Saved to notes' });
    return noteId;
  } catch (error) {
    toast({ text: errorMessage(error) });
    return undefined;
  }
}

/** Deletes the note a message was saved as; true once it is gone. A refusal shows as a toast. */
export async function removeMessageNote({ machineKey, noteId }: { machineKey: MachineKey; noteId: string }): Promise<boolean> {
  try {
    await deleteNote(host, noteId, { env: machineKey });
    await refreshNotes(machineKey);
    toast({ text: 'Removed from notes' });
    return true;
  } catch (error) {
    toast({ text: errorMessage(error) });
    return false;
  }
}
