import { sessionIdLine, type SessionRow } from '@minicode/core';
import type { FallbackModel } from '@minicode/protocol';
import { copyText } from '../../chat/copy';
import type { ClientCommands } from '../../data/commands';
import { openSheet } from '../../sheets/sheetContext';
import type { SessionMenuAction } from '../../sheets/SessionSheets';
import { rowTitle } from './RowBody';
import { archiveSession, deleteSession, pausedWith, pinSession, renameSession, setReminder, setSessionFallback, unarchiveSession, type SessionTarget } from './sessionActions';
import { modelKey, modelLabel } from '../sessionOptions';


export type MenuSession = Pick<SessionRow, 'id' | 'projectId' | 'harness' | 'title' | 'cwd' | 'pinned' | 'archived' | 'branch' | 'providerSessionId'> & {
  fallback?: { disabled: boolean; models: FallbackModel[]; primary: string };
};
/** The session's machine, for the delete confirmation, and its pending reminder (D20). */
export type MenuPlace = { machineName: string; reminderAt?: number };

/**
 * The session menu and the sheet each action opens (mockup `menu`, app.js:656-667; D22, D69):
 * Pin, Rename, Copy session ID (both ids on one line, core `sessionIdLine`) with the Copied toast,
 * Remind me, Archive or Unarchive, Delete after a confirmation. An archived session gets only Rename,
 * Copy session ID, Unarchive and Delete. Resolves with the action that went through, so the caller
 * can follow it (leave a chat that was archived or deleted, reload reminders).
 */
export async function runSessionMenu(client: ClientCommands, target: SessionTarget, session: MenuSession, place: MenuPlace): Promise<SessionMenuAction | undefined> {
  const title = rowTitle(session);
  const branch = session.branch ?? undefined;
  const archived = !!session.archived;
  const fallback = session.fallback;
  const first = fallback?.models[0];
  const fallbackValue = fallback && (fallback.disabled ? 'Off' : first
    ? modelLabel(first.model) + (fallback.models.length > 1 ? ` +${fallback.models.length - 1}` : '')
    : 'Machine defaults');
  const action = await openSheet('session-menu', {
    sessionId: session.id, title,
    pinned: !!session.pinned, archived, ...(place.reminderAt === undefined || archived ? {} : { reminderAt: place.reminderAt }),
    ...(fallbackValue && !archived ? { fallbackValue } : {}),
  });
  let done = false;
  if (action === 'pin' || action === 'unpin') done = await pinSession(target, session, action === 'pin');
  else if (action === 'archive') done = await archiveSession(client, target, session);
  else if (action === 'unarchive') done = await unarchiveSession(client, target, session);
  else if (action === 'rename') {
    const text = await openSheet('rename', { title });
    if (text) done = await renameSession(client, target, session, text);
  } else if (action === 'fallback' && fallback) {
    const choice = await openSheet('session-fallback', { selected: fallback.disabled ? 'off' : first ? 'model' : 'machine' });
    if (choice === 'machine' || choice === 'off') done = await setSessionFallback(client, target, session, choice === 'machine' ? null : []);
    if (choice === 'model') {
      let picked: FallbackModel | undefined;
      await openSheet('model', {
        machine: target.machine, projectId: session.projectId, excluded: modelKey({ harness: session.harness, id: fallback.primary }),
        ...(first ? { selected: modelKey({ harness: first.harness, id: first.model }), settings: first.modelSettings ?? {} } : {}),
        onChange: ({ model, modelSettings }) => { picked = { harness: model.harness, model: model.id, modelSettings }; },
      });
      if (picked) done = await setSessionFallback(client, target, session, [picked]);
    }
  } else if (action === 'copy-session-id') done = await copyText(sessionIdLine(session.id, session.harness, session.providerSessionId));
  else if (action === 'remind') {
    const choice = await openSheet('remind', place.reminderAt === undefined ? {} : { reminderAt: place.reminderAt });
    if (choice) done = await setReminder(target, session.id, choice, place.reminderAt);
  } else if (action === 'delete') {
    const automations = await pausedWith(target, session.id);
    if (automations && await openSheet('delete-confirm', { title, machine: place.machineName, ...(branch ? { branch } : {}), automations })) done = await deleteSession(client, target, session);
  }
  return done ? action : undefined;
}
