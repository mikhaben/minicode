import * as Haptics from 'expo-haptics';
import { host } from '@minicode/host';
import { automationsPausedWith, forkRefusalMessage, formatSessionTitle, type HarnessId, type SessionRow } from '@minicode/core';
import type { SessionUpdateParams } from '@minicode/protocol';
import { errorMessage } from '../../app/types';
import { operationKey, type ClientCommands } from '../../data/commands';
import type { MachineKey } from '../../data/machines';
import { openSheet } from '../../sheets/sheetContext';
import { toast } from '../../ui/Toast';


/** The machine a session lives on, which its commands go to (D65, part 3 I-D1). */
export type SessionTarget = { machine: MachineKey };
type Session = Pick<SessionRow, 'id' | 'projectId' | 'harness'>;

/** Tells why a command did not go through: refused, or sent without a confirmation (mobile-app D09). */
function report(client: ClientCommands, key: string) {
  const operation = client.getSnapshot().operations.get(key);
  if (operation?.kind === 'refused') toast({ text: operation.message });
  else if (operation?.kind === 'uncertain') toast({ text: `Not confirmed yet. ${operation.message ?? ''}`.trim() });
  else if (operation?.kind === 'pending') toast({ text: 'The last change to this session is still on its way' });
}

async function update(client: ClientCommands, target: SessionTarget, session: Session, patch: Pick<SessionUpdateParams, 'archived' | 'title' | 'fallbackModels'>): Promise<boolean> {
  const key = operationKey(target.machine, `update:${session.id}`);
  const result = await client.execute(key, 'sessions.update', { projectId: session.projectId, sessionId: session.id, ...patch }, target);
  if (result === undefined) { report(client, key); return false; }
  client.clearAccepted(key);
  return true;
}

export function setSessionFallback(client: ClientCommands, target: SessionTarget, session: Session, fallbackModels: SessionUpdateParams['fallbackModels']): Promise<boolean> {
  return update(client, target, session, { fallbackModels });
}

export async function pausedWith(target: SessionTarget, sessionId: string): Promise<string[] | undefined> {
  try {
    return await automationsPausedWith(sessionId, { env: target.machine });
  } catch (error) {
    toast({ text: `Finding the automations that run into this session failed: ${errorMessage(error)}` });
    return undefined;
  }
}

/** Archives with an Undo toast that unarchives (D22; 3.5 s, mockup toast policy). */
export async function archiveSession(client: ClientCommands, target: SessionTarget, session: Session, open = openSheet): Promise<boolean> {
  const automations = await pausedWith(target, session.id);
  if (automations === undefined || (automations.length && !await open('archive-confirm', { automations }))) return false;
  const key = operationKey(target.machine, `update:${session.id}`);
  const params = { projectId: session.projectId, sessionId: session.id, archived: true };
  let result = await client.execute(key, 'sessions.update', params, target);
  if (result === undefined) {
    const operation = client.getSnapshot().operations.get(key);
    if (operation?.kind !== 'refused' || operation.reason !== 'session_working') { report(client, key); return false; }
    if (!await open('stop-archive', {})) return false;
    result = await client.execute(key, 'sessions.update', { ...params, stopWorking: true }, target);
    if (result === undefined) { report(client, key); return false; }
  }
  client.clearAccepted(key);
  void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
  toast({ text: 'Archived', undo: () => { void unarchiveSession(client, target, session); } });
  return true;
}
export async function unarchiveSession(client: ClientCommands, target: SessionTarget, session: Session): Promise<boolean> {
  if (!await update(client, target, session, { archived: false })) return false;
  toast({ text: 'Moved back to home' });
  return true;
}
/** Pins for this app on the session's machine (the organization's `pins`), which its list shows once the machine answers. */
export async function pinSession(target: SessionTarget, session: Session, pinned: boolean): Promise<boolean> {
  try {
    await host.call('pins.set', { sessionId: session.id, pinned }, { env: target.machine });
  } catch (error) {
    toast({ text: errorMessage(error) });
    return false;
  }
  toast({ text: pinned ? 'Pinned' : 'Unpinned' });
  return true;
}
/** Stores the desktop's harness-prefixed title (D22, core `formatSessionTitle`). */
export async function renameSession(client: ClientCommands, target: SessionTarget, session: Session, text: string): Promise<boolean> {
  if (!await update(client, target, session, { title: formatSessionTitle(session.harness as HarnessId, text) })) return false;
  toast({ text: 'Renamed' });
  return true;
}
export async function forkSession(client: ClientCommands, target: SessionTarget, session: Session): Promise<string | undefined> {
  const key = operationKey(target.machine, `fork:${session.id}`);
  const result = await client.execute(key, 'sessions.fork', { sessionId: session.id }, target);
  if (result === undefined) {
    const operation = client.getSnapshot().operations.get(key);
    const worded = operation?.kind === 'refused' ? forkRefusalMessage(operation.reason) : undefined;
    if (worded) toast({ text: worded });
    else report(client, key);
    return undefined;
  }
  client.clearAccepted(key);
  void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
  return result.sessionId;
}

export async function deleteSession(client: ClientCommands, target: SessionTarget, session: Session): Promise<boolean> {
  const key = operationKey(target.machine, `delete:${session.id}`);
  const result = await client.execute(key, 'sessions.delete', { projectId: session.projectId, sessionId: session.id }, target);
  if (result === undefined) { report(client, key); return false; }
  client.clearAccepted(key);
  void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success);
  toast({ text: 'Deleted' });
  return true;
}

/** A reminder lives on the session's machine (D20); `label` names the preset. */
export async function setReminder(target: SessionTarget, sessionId: string, choice: { dueAt: number; label: string } | 'clear', current?: number): Promise<boolean> {
  try {
    if (choice === 'clear') await host.call('reminders.clear', { sessionId, ...(current === undefined ? {} : { expectedDueAt: current }) }, { env: target.machine });
    else await host.call('reminders.set', { sessionId, dueAt: choice.dueAt }, { env: target.machine });
    toast({ text: choice === 'clear' ? 'Reminder cleared' : `Reminder set: ${choice.label}` });
    return true;
  } catch (error) {
    toast({ text: errorMessage(error) });
    return false;
  }
}
