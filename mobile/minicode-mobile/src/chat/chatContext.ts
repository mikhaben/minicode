import { createContext, useContext } from 'react';
import type { HostModelCatalog } from '@minicode/protocol';
import type { MachineKey } from '../data/machines';


/** Where a note's source points: the session and the message block (D10, D78). */
export type NoteSource = { sessionId: string; blockId: string; text: string; noteId?: string };

/**
 * What every turn row of one chat shares. ChatScreen creates it once per session and keeps it
 * stable (handlers read the latest state through refs), so memoized rows never re-render for it (PC-2).
 */
export type ChatActions = {
  machineKey: MachineKey;
  sessionId: string;
  projectId: string;
  /** The project's folder and machine, for its mascot and appearance. */
  project: { cwd: string; machine: MachineKey };
  /** The machine's name as the header shows it. */
  machineName: string;
  editLast: (text: string) => void;
  /** Saves the message as a note, or removes the note `source.noteId` names (D10, D78). */
  note: (source: NoteSource) => void;
  /** Signs in to `harness` on the chat's machine: its sign-in sheet for Claude Code and Codex, that machine's Accounts for the rest. */
  signIn: (harness: string) => void;
};

export const ChatContext = createContext<ChatActions | undefined>(undefined);

/** The chat project's model catalog, kept apart from `ChatActions` so loading it re-renders only its readers. */
export const ChatModelsContext = createContext<HostModelCatalog | undefined>(undefined);
export function useChat(): ChatActions {
  const chat = useContext(ChatContext);
  if (!chat) throw new Error('ChatContext is missing');
  return chat;
}
