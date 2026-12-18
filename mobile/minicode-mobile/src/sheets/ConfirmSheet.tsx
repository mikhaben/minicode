import { StyleSheet, View } from 'react-native';
import { resetConfirmationText, stopAllMessage, type StopAllWork } from '@minicode/core';
import { Button } from '../ui/Button';
import type { MachineWork } from '../data/commands';
import { closeSheet, type SheetContentProps } from './sheetContext';
import { SheetHeader } from './SheetHeader';
import { ConfirmText } from './sheetParts';


/** A confirmation (mockup `.confirm`, app.js:637-645): title, an optional paragraph, the action, danger unless it says otherwise, then Cancel or `cancel`. */
export function ConfirmContent({ title, text, action, cancel = 'Cancel', variant = 'danger', onConfirm, onCancel }: { title: string; text?: string; action: string; cancel?: string; variant?: 'danger' | 'primary'; onConfirm: () => void; onCancel: () => void }) {
  return <View>
    <SheetHeader title={title} />
    {text ? <ConfirmText text={text} /> : null}
    <View style={styles.buttons}>
      <Button label={action} variant={variant} onPress={onConfirm} />
      <Button label={cancel} onPress={onCancel} />
    </View>
  </View>;
}

export type DisconnectConfirmProps = { name: string; work?: MachineWork };
export function DisconnectConfirmSheet({ name, work, resolve }: SheetContentProps<'disconnect-confirm'>) {
  const kept = work ? unconfirmedText(work) : '', stays = work && work.pending + work.uncertain === 1 ? 'stays' : 'stay';
  const gone = work ? [draftsText(work), queuedText(work)].filter(Boolean).join(' and ') : '';
  return <ConfirmContent title={`Disconnect ${name}?`} action="Disconnect" onConfirm={() => resolve(true)} onCancel={closeSheet}
    text={`This iPhone’s pairing with ${name} ends. To connect again, you need a new pairing code from ${name}.${gone ? ` Your ${gone} will be deleted.` : ''}${kept ? ` Your ${kept} ${stays} here for when you connect again.` : ''}`} />;
}

export type ResetConfirmProps = { name: string; work: MachineWork };
/**
 * Connect a reset machine (owner 2026-10-14, "Replace, ask on drafts"): its sessions went with its
 * database, so the drafts and unconfirmed commands this iPhone kept for them are deleted.
 */
export function ResetConfirmSheet({ name, work, resolve }: SheetContentProps<'reset-confirm'>) {
  return <ConfirmContent title={`${name} was reset`} action="Connect" onConfirm={() => resolve(true)} onCancel={closeSheet} text={`${[workText(work), queuedText(work)].filter(Boolean).join(' and ')} will be deleted.`} />;
}
/** "2 drafts and 1 unconfirmed command"; pending and uncertain commands both count as unconfirmed. */
function draftsText(work: MachineWork): string {
  return work.drafts ? `${work.drafts} draft${work.drafts === 1 ? '' : 's'}` : '';
}
function unconfirmedText(work: MachineWork): string {
  const pending = work.pending + work.uncertain;
  return pending ? `${pending} unconfirmed command${pending === 1 ? '' : 's'}` : '';
}
function workText(work: MachineWork): string {
  return [draftsText(work), unconfirmedText(work)].filter(Boolean).join(' and ');
}
function queuedText(work: MachineWork): string {
  return work.queued ? `${work.queued} queued message${work.queued === 1 ? '' : 's'}` : '';
}

/** Settings › Appearance › Reset to defaults. */
export function AppearanceResetSheet({ resolve }: SheetContentProps<'appearance-reset'>) {
  return <ConfirmContent title="Reset appearance?" action="Yes" onConfirm={() => resolve(true)} onCancel={closeSheet} />;
}

export type NoteDeleteProps = { title: string };
/** Delete note? (mockup app.js:757). */
export function NoteDeleteSheet({ title, resolve }: SheetContentProps<'note-delete'>) {
  return <ConfirmContent title="Delete note?" action="Delete" onConfirm={() => resolve(true)} onCancel={closeSheet} text={`“${title || 'Untitled'}” is removed from your notes.`} />;
}

/** Leaving the note editor with edits Done never saved (D83). */
export function NoteDiscardSheet({ resolve }: SheetContentProps<'note-discard'>) {
  return <ConfirmContent title="Discard changes?" action="Discard" cancel="Keep editing" onConfirm={() => resolve(true)} onCancel={closeSheet} />;
}

/** `keepable`: only a Claude setup token changes, so the sessions may keep their login (backend D271). */
export type SessionsStopProps = { count: number; action: string; keepable?: boolean };
export const SESSIONS_STOP_TEXT = 'Running sessions on that login stop like pressing Stop and continue with their next message on the new login; queued messages wait.';
export const SESSIONS_KEEP_TEXT = 'Kept running, they stay on the login they started with until their Claude process restarts. Stopped, each continues with its next message on the new login; queued messages wait.';
/**
 * Activate or park while sessions run on the login (root D22, E12): they stop first, so it asks.
 * A setup token change can also leave them running.
 */
export function SessionsStopSheet({ count, action, keepable, resolve }: SheetContentProps<'sessions-stop'>) {
  const sessions = `${count} running session${count === 1 ? '' : 's'}`;
  if (!keepable) return <ConfirmContent title={`Stop ${sessions}?`} action={action} onConfirm={() => resolve('stop')} onCancel={closeSheet} text={SESSIONS_STOP_TEXT} />;
  return <View>
    <SheetHeader title={`${action} with ${sessions}?`} />
    <ConfirmText text={SESSIONS_KEEP_TEXT} />
    <View style={styles.buttons}>
      <Button label="Keep running" variant="primary" onPress={() => resolve('keep')} />
      <Button label="Stop sessions" variant="danger" onPress={() => resolve('stop')} />
      <Button label="Cancel" onPress={closeSheet} />
    </View>
  </View>;
}

export type UseResetProps = { provider: 'claude' | 'codex' | 'antigravity'; name: string; expires?: string };
/** Use reset (desktop AccountsView `UseResetDialog`): it spends one of the login's limit resets now. */
export function UseResetSheet({ provider, name, expires, resolve }: SheetContentProps<'use-reset'>) {
  return <ConfirmContent title="Use a limit reset?" action="Use reset" onConfirm={() => resolve(true)} onCancel={closeSheet}
    text={resetConfirmationText(provider, name, expires ?? null)} />;
}

/** `on`: the switch asked for, on or off. */
export type OperatorConfirmProps = { title: string; machineName: string; on: boolean };
/**
 * Turn on Operator? (D237, approved mock `op-confirm`): the session's agent then reaches every
 * session on its machine. Turn off Operator? (D107): it then reaches only the agents it starts.
 */
export function OperatorConfirmSheet({ title, machineName, on, resolve }: SheetContentProps<'operator-confirm'>) {
  return on
    ? <ConfirmContent title="Turn on Operator?" action="Turn on" variant="primary" onConfirm={() => resolve(true)} onCancel={closeSheet}
      text={`${title} can then see every project and session on ${machineName}, and read, start, message, stop and rename any of them.`} />
    : <ConfirmContent title="Turn off Operator?" action="Turn off" variant="primary" onConfirm={() => resolve(true)} onCancel={closeSheet}
      text={`${title} then reaches only the agents it starts, not the other projects and sessions on ${machineName}.`} />;
}

export type StopAllProps = { work: StopAllWork };
/**
 * Stop all (backend D283), the iPhone's Stop while the session is idle and work runs under it:
 * it names what stops. Work its harness can't stop is said so, and with nothing else there is
 * nothing to confirm.
 */
export function StopAllSheet({ work, resolve }: SheetContentProps<'stop-all'>) {
  const text = stopAllMessage(work);
  if (work.agents.length || work.commands.length)
    return <ConfirmContent title="Stop all work?" action="Stop all" onConfirm={() => resolve(true)} onCancel={closeSheet} text={text} />;
  return <View>
    <SheetHeader title="Stop all work?" />
    <ConfirmText text={text} />
    <View style={styles.buttons}>
      <Button label="OK" onPress={closeSheet} />
    </View>
  </View>;
}

const styles = StyleSheet.create({
  buttons: { gap: 8 },
});
