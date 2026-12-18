import { useSyncExternalStore } from 'react';
import { automationComposerText, automationOutgoingText, queuedEditChanged, type AutomationMention, type EditHold } from '@minicode/core';
import type { Attachment } from '@minicode/protocol';
import { draftKey, type UploadItem } from '../data/commands';
import type { MachineKey } from '../data/machines';
import { readyAttachments } from './attachments/useUploads';

/**
 * What became of an edit: saved (`attachments` left out when the files did not change), given
 * back unchanged (`cancel`), emptied (`remove`), or, once its message left the queue, sent as a
 * new message.
 */
export type QueuedEditResult =
  | { action: 'save'; text: string; attachments?: Attachment[] }
  | { action: 'cancel' }
  | { action: 'remove' }
  | { action: 'send'; text: string; attachments: Attachment[] };

/**
 * A queued message being edited. It lives here, apart from the composer's draft and from the
 * field or sheet showing it, until the machine confirmed what became of it or the user discarded
 * it: a sheet swiped away, the chat closed, a save that failed and the app going to the background
 * all leave it here, and the field shows it again, or its line in the queue opens its sheet. The files added to it upload in its own draft (`queuedEditDraftKey`).
 * In memory only, as the composer's draft is (`data/storage.ts`): quitting the app ends it.
 */
export type QueuedEdit = {
  queueId: string;
  /** Open in the composer's field, which held nothing when the edit began, rather than in its sheet. */
  inField?: boolean;
  /** The message the edit is measured against: as the edit began, or the version the user picked over a `conflict`. */
  original: { text: string; files: readonly Attachment[] };
  text: string;
  automations?: readonly AutomationMention[];
  /** The message's own files the edit keeps. */
  kept: readonly Attachment[];
  hold: EditHold;
  /** A save, removal, release or send on its way; the edit stays until the machine answers. */
  saving: boolean;
  /** Why the last save didn't go through. */
  error?: string;
  /**
   * The message as the machine has it, when it refused the edit's save or removal because another
   * device changed it after the edit began (backend D275). Nothing saves the edit over it until
   * the user keeps one of the two.
   */
  conflict?: { text: string; files: readonly Attachment[] };
  /** Sent as a new message without the machine confirming it: only that same message goes again. */
  unconfirmed?: boolean;
  /**
   * The command of the new message the edit went as while the machine holds it for its Undo
   * window: the edit ends once that hold does, unless Undo took the message back to the edit.
   */
  sending?: string;
};

/** The edit's own draft, which holds the files picked for it while they upload. */
export const queuedEditDraftKey = (machineKey: MachineKey, sessionId: string, queueId: string) =>
  `${draftKey(machineKey, { sessionId })}:queued-edit:${queueId}`;

/** What names a file across versions of a queued message: its blob, or its path on the machine. */
export const fileSource = (file: Attachment) => file.blobId ? `blob:${file.blobId}` : `path:${file.path ?? file.name}`;

/**
 * What the edit decides as it stands, with `uploads` its draft's files: once the message left
 * the queue (`gone`) it goes as a new message, or nowhere when nothing is left of it; emptied, it
 * removes the message; untouched, it gives the message back.
 */
export function queuedEditResult(edit: QueuedEdit, uploads: readonly UploadItem[], gone: boolean): QueuedEditResult {
  const files = [...edit.kept, ...readyAttachments(uploads)];
  const text = automationOutgoingText(edit.text.trim(), edit.automations ?? []);
  const content = !!text || edit.kept.length > 0 || uploads.length > 0;
  if (gone) return content ? { action: 'send', text, attachments: files } : { action: 'cancel' };
  if (!content) return { action: 'remove' };
  const changed = uploads.length > 0
    || queuedEditChanged({ text: edit.original.text, files: edit.original.files.map(fileSource) }, { text, files: files.map(fileSource) });
  if (!changed) return { action: 'cancel' };
  const sameFiles = uploads.length === 0 && edit.kept.length === edit.original.files.length
    && edit.kept.every((file, index) => fileSource(file) === fileSource(edit.original.files[index]!));
  return { action: 'save', text, ...(sameFiles ? {} : { attachments: files }) };
}

const edits = new Map<string, QueuedEdit>();
const listeners = new Set<() => void>();
const keyOf = (machineKey: MachineKey, sessionId: string) => draftKey(machineKey, { sessionId });

/** The session's queued edit, at most one. */
export function queuedEditOf(machineKey: MachineKey, sessionId: string): QueuedEdit | undefined {
  return edits.get(keyOf(machineKey, sessionId));
}

export function setQueuedEdit(machineKey: MachineKey, sessionId: string, edit: QueuedEdit | undefined) {
  const key = keyOf(machineKey, sessionId);
  if (edit) edits.set(key, edit);
  else edits.delete(key);
  for (const listener of listeners) listener();
}

const holdAsks = new Map<string, Promise<void>>();
/**
 * The hold still being asked for the session's edit of `queueId`, which a save waits for instead
 * of asking again. It is kept here with the edit, so a composer mounted again finds it.
 */
export function askingHold(machineKey: MachineKey, sessionId: string, queueId: string): Promise<void> | undefined {
  return holdAsks.get(`${keyOf(machineKey, sessionId)}:${queueId}`);
}
export function trackHold(machineKey: MachineKey, sessionId: string, queueId: string, answered: Promise<void>) {
  const key = `${keyOf(machineKey, sessionId)}:${queueId}`;
  holdAsks.set(key, answered);
  void answered.finally(() => { if (holdAsks.get(key) === answered) holdAsks.delete(key); });
}

/** Changes the session's edit of `queueId`, if it is still the one. */
export function patchQueuedEdit(machineKey: MachineKey, sessionId: string, queueId: string, patch: (edit: QueuedEdit) => QueuedEdit) {
  const edit = queuedEditOf(machineKey, sessionId);
  if (edit?.queueId !== queueId) return;
  const next = patch(edit);
  if (next !== edit) setQueuedEdit(machineKey, sessionId, next);
}

/**
 * After a `conflict`, keeps the version another device saved (`newer`: its text and files replace
 * the edit's; the caller drops the files picked for it) or the edit, which then saves over it.
 */
export function keepQueuedVersion(machineKey: MachineKey, sessionId: string, queueId: string, newer: boolean) {
  patchQueuedEdit(machineKey, sessionId, queueId, current => current.conflict ? {
    ...current, original: current.conflict, conflict: undefined, error: undefined, ...(newer ? { ...automationComposerText(current.conflict.text), kept: current.conflict.files } : {}),
  } : current);
}

export function useQueuedEdit(machineKey: MachineKey, sessionId: string): QueuedEdit | undefined {
  return useSyncExternalStore(
    listener => { listeners.add(listener); return () => { listeners.delete(listener); }; },
    () => queuedEditOf(machineKey, sessionId),
  );
}
