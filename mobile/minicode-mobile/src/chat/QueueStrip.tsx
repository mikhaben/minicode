import { memo, useEffect, useMemo, useRef } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { canSteer, forceSteerable, isCompactingSession, queuedEditTag, readableAutomationText, queuedFiles, queuedSteers, runningTurnHarness, SESSION_BUSY, steeringQueued, type HarnessId, type QueuedFile } from '@minicode/core';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import { isKnownBlock, type Attachment, type HostSession } from '@minicode/protocol';
import { useClient } from '../app/ClientContext';
import { retained, type LoadState } from '../app/types';
import { operationKey, unresolved } from '../data/commands';
import { useSessionSelector } from '../data/sessionStore';
import type { QueueMode } from '../sheets/QueuedMessageSheet';
import { font, radius, size } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Icon } from '../ui/Icon';
import { useChat } from './chatContext';
import { OperationView } from './OperationView';
import { QueuedFiles } from './QueuedFiles';


/**
 * The user's own queued message as its line shows it: its text, or its files' count when it has
 * none (`filesOnly`, whose line shows the files alone), and the files it carries.
 */
export type QueuedLine = { id: string; text: string; files?: readonly QueuedFile<Attachment>[]; filesOnly?: boolean };
/** A message sent from this iPhone that the machine's queue does not show yet: first when it is a Steer waiting for the harness. */
export type PendingLine = QueuedLine & { first: boolean };
/** The session's queued edit (`queuedEdits`) as its line shows it; `status` replaces the tag while the edit is not plainly held. */
export type EditLine = QueuedLine & { status?: string };
/** A message with only attachments reads as their count. */
export const attachmentsLabel = (files: number) => files === 1 ? '1 attachment' : `${files} attachments`;

/** The queue waits for Resume: the daemon paused it when a turn ended without settling, and nothing runs now. */
export function pausedOf(state: LoadState<HostSession>): boolean {
  const value = retained(state);
  return !!value && value.session.queueStatus === 'paused' && value.status !== 'running' && !value.session.busy;
}

const NO_LINES: readonly QueuedLine[] = [];
/**
 * The user's own queued messages in order; a message with only attachments reads as their count.
 * Another session's waits at the transcript's end instead (`PendingAgentMessages`).
 */
export function queuedLinesOf(state: LoadState<HostSession>): readonly QueuedLine[] {
  const messages = (retained(state)?.session.queuedMessages ?? []).filter(item => !item.agentMessages?.length);
  if (!messages.length) return NO_LINES;
  return messages.map(item => {
    const text = readableAutomationText(item.text).trim(), files = queuedFiles(item.attachments);
    return { id: item.id, text: text || attachmentsLabel(files.length), files, filesOnly: !text && files.length > 0 };
  });
}
export const sameLines = (a: readonly QueuedLine[], b: readonly QueuedLine[]) => a === b
  || (a.length === b.length && a.every((line, index) => line.id === b[index]!.id && line.text === b[index]!.text && sameFiles(line.files, b[index]!.files)));
const sameFiles = (a: readonly QueuedFile[] = [], b: readonly QueuedFile[] = []) => a.length === b.length && a.every((file, index) => file.key === b[index]!.key && file.file.name === b[index]!.file.name);
/** Every queued message's id, the user's and other sessions', one per line. */
const queuedIdsOf = (state: LoadState<HostSession>) => (retained(state)?.session.queuedMessages ?? []).map(item => item.id).join('\n');
/** The queued Steers the machine is already handing to the harness, one id per line. */
const steersOf = (state: LoadState<HostSession>) => {
  const value = retained(state);
  return value ? queuedSteers(value.session.queuedMessages ?? [], value.session.harness as HarnessId).join('\n') : '';
};
/** Whether a turn runs and whether the queue is paused, as `steeringQueued` reads them, and the session's harness. */
const runOf = (state: LoadState<HostSession>) => {
  const value = retained(state);
  return `${!!value && (value.status === 'running' || !!value.session.busy)}\n${value?.session.queueStatus === 'paused'}\n${value ? runningTurnHarness(value) ?? value.session.harness : ''}\n${!!value && isCompactingSession(value)}`;
};

export function stopRequested(state: LoadState<HostSession>): boolean {
  const value = retained(state);
  return !!value?.runId && !!value.session.blocks?.some(block =>
    isKnownBlock(block) && block.role === 'user' && block.turn?.runId === value.runId && !!block.turn?.stoppedBy);
}

/** The queue's messages whose delivery is uncertain, one id per line (backend D214). */
export const uncertainOf = (state: LoadState<HostSession>) => (retained(state)?.session.uncertainQueueIds ?? []).join('\n');

/**
 * "Queue paused" with Resume, which starts the queue's head (`sessions.queue.resume`); without
 * `resumable`, the pause alone. While an `uncertain` message holds the queue, the machine refuses
 * Resume, so the pause says what lets it go instead.
 */
export function QueuePaused({ disabled, resumable = true, uncertain = false }: { disabled: boolean; resumable?: boolean; uncertain?: boolean }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const chat = useChat();
  const { client, snapshot } = useClient();
  const resumeKey = operationKey(chat.machineKey, `queue.resume:${chat.sessionId}`);
  const resuming = unresolved(snapshot.operations.get(resumeKey));
  const resume = () => { void client.execute(resumeKey, 'sessions.queue.resume', { sessionId: chat.sessionId }, { machine: chat.machineKey }); };
  return <View style={styles.line}>
    <Icon name="pause" size={font.meta} color={theme.textTertiary} />
    <Text style={styles.paused}>{uncertain ? 'Queue paused: discard the uncertain message to resume' : 'Queue paused'}</Text>
    {resumable && !uncertain && <Pressable accessibilityRole="button" accessibilityLabel="Resume the queue" accessibilityState={{ disabled: disabled || resuming }} disabled={disabled || resuming} hitSlop={8} onPress={resume}>
      <Text style={[styles.action, (disabled || resuming) && styles.disabled]}>Resume</Text>
    </Pressable>}
  </View>;
}

/** The commands on one queued message, whose refusal shows only while it is still queued. */
const MESSAGE_COMMANDS = ['queue.remove', 'queue.steer', 'queue.forceSteer', 'queue.move', 'queue.update', 'queue.hold', 'queue.release'];

const NO_PENDING: readonly PendingLine[] = [];
export const QueueStrip = memo(function QueueStrip({ disabled, edit, pendingLines = NO_PENDING, onOpen, onOpenEdit }: {
  disabled: boolean; edit?: EditLine; pendingLines?: readonly PendingLine[];
  onOpen: (line: QueuedLine, mode: QueueMode, clearable: boolean, moveBefore?: string) => void; onOpenEdit: () => void;
}) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const chat = useChat();
  const { client, snapshot } = useClient();
  const paused = useSessionSelector(chat.machineKey, chat.sessionId, pausedOf);
  const lines = useSessionSelector(chat.machineKey, chat.sessionId, queuedLinesOf, sameLines);
  const queuedIds = useSessionSelector(chat.machineKey, chat.sessionId, queuedIdsOf);
  const steers = useSessionSelector(chat.machineKey, chat.sessionId, steersOf);
  const uncertainIds = useSessionSelector(chat.machineKey, chat.sessionId, uncertainOf);
  const uncertain = new Set(uncertainIds ? uncertainIds.split('\n') : []);
  const [runningText, pausedText, harness, compacting] = useSessionSelector(chat.machineKey, chat.sessionId, runOf).split('\n');
  const running = runningText === 'true', queuePaused = pausedText === 'true';
  const forceable = !!harness && forceSteerable(harness as HarnessId);
  const resumeKey = operationKey(chat.machineKey, `queue.resume:${chat.sessionId}`);
  const prefixes = MESSAGE_COMMANDS.map(name => operationKey(chat.machineKey, `${name}:${chat.sessionId}:`));
  const ids = queuedIds.split('\n');
  const queued = new Set(ids);
  const held = useSessionSelector(chat.machineKey, chat.sessionId, state => retained(state)?.session.editingQueuedMessageId);
  // The commands that put a line on its way, by the line's id.
  const marks = [...snapshot.operations].flatMap(([key, operation]) => {
    const prefix = prefixes.find(item => key.startsWith(item));
    const steered = prefix?.includes('queue.steer:') && operation.kind === 'accepted';
    return prefix && (steered || (operation.kind === 'refused' && operation.reason === SESSION_BUSY)) ? [{ key, id: key.slice(prefix.length) }] : [];
  });
  const sent = snapshot.operations.get(operationKey(chat.machineKey, `send:${chat.sessionId}`));
  const steeredSend = sent?.kind === 'accepted' && sent.method === 'sessions.steer' ? [sent.command.commandId] : [];
  const markedIds = [...marks.map(mark => mark.id), ...steeredSend, ...(steers ? steers.split('\n') : [])].join('\n');
  // A Force steer under way: its row stays locked from the tap until it leaves the queue, the forced Stop having ended the turn.
  const forcePrefix = operationKey(chat.machineKey, `queue.forceSteer:${chat.sessionId}:`);
  const forcing = new Set([...snapshot.operations].flatMap(([key, operation]) =>
    key.startsWith(forcePrefix) && operation.kind !== 'refused' && !queuePaused ? [key.slice(forcePrefix.length)] : []).filter(id => queued.has(id)));
  const steering = useMemo(() => steeringQueued(markedIds ? markedIds.split('\n') : [], { ids: queuedIds.split('\n'), running, paused: queuePaused }), [markedIds, queuedIds, running, queuePaused]);
  // A line the machine gave back forgets what marked it: its accepted Steer at once, a refusal once it
  // showed as on its way (one refused while the queue was paused stays, as any refusal does).
  const shown = useRef<ReadonlySet<string>>(new Set());
  useEffect(() => {
    for (const mark of marks) if (!steering.has(mark.id) && (snapshot.operations.get(mark.key)?.kind === 'accepted' || shown.current.has(mark.id))) client.forget(mark.key);
    shown.current = steering;
    // A forced line that left the queue was sent, or given back: its Force steer has nothing left to show.
    for (const [key, operation] of snapshot.operations)
      if (key.startsWith(forcePrefix) && operation.kind === 'accepted' && !queued.has(key.slice(forcePrefix.length))) client.forget(key);
  });
  const operations = [...snapshot.operations].flatMap(([key, operation]) => {
    if (operation.kind === 'accepted') return [];
    if (key === resumeKey) return [key];
    const prefix = prefixes.find(item => key.startsWith(item));
    if (!prefix) return [];
    const id = key.slice(prefix.length);
    if (operation.kind === 'refused' && operation.reason === SESSION_BUSY && steering.has(id)) return [];
    if (operation.kind === 'pending' && key.startsWith(forcePrefix)) return [];
    return operation.kind !== 'refused' || queued.has(id) ? [key] : [];
  });
  const stopped = useSessionSelector(chat.machineKey, chat.sessionId, stopRequested);
  const stopping = stopped || unresolved(snapshot.operations.get(operationKey(chat.machineKey, `stop:${chat.sessionId}`)));
  const canForce = forceable && !forcing.size && !uncertain.size && !stopping;
  const clearable = lines.length > 1 && !edit && !held && !uncertain.size && !steering.size && !forcing.size;
  const front = compacting === 'true' && !forcing.size && !uncertain.size && !edit && !held ? ids[0] : undefined;
  function modeFor(id: string): QueueMode {
    if (held === id) return 'held';
    if (uncertain.has(id)) return 'discard';
    if (forcing.has(id)) return 'sending';
    if (compacting === 'true') {
      if (steering.has(id) && canForce) return 'stop';
      return 'queued';
    }
    if (steering.has(id)) return canForce ? 'force' : 'steering';
    return running && !queuePaused && !stopping && harness && canSteer(harness) ? 'steer' : 'queued';
  }
  const pendingRow = (line: PendingLine) => {
    if (lines.some(item => item.id === line.id)) return null;
    return <View key={line.id} testID="queue-pending" style={styles.row}>
      <Icon name="listEnd" size={14} color={theme.textTertiary} />
      <Text numberOfLines={1} style={[styles.text, styles.message]}>{line.text}</Text>
    </View>;
  };
  return <>
    {operations.map(key => <OperationView key={key} operationKey={key} />)}
    {(lines.length > 0 || pendingLines.length > 0 || edit) && <View testID="queue" style={styles.list}>
      {paused && <QueuePaused disabled={disabled} uncertain={uncertain.size > 0} />}
      {pendingLines.filter(line => line.first).map(pendingRow)}
      {lines.map(line => {
        const edited = edit?.id === line.id;
        const text = edited ? edit.text : line.text;
        const shown = edited ? edit : line;
        const blocked = !edited && (disabled || prefixes.some(prefix => unresolved(snapshot.operations.get(prefix + line.id))));
        return <Pressable key={line.id} accessibilityRole="button" accessibilityLabel={`${text}, ${edited ? 'open edit' : 'actions'}`}
          accessibilityHint={edited ? edit.status ?? queuedEditTag({ ids, running, paused: queuePaused }, line.id) : undefined}
          accessibilityState={{ disabled: blocked }} disabled={blocked}
          onPress={() => { if (edited) onOpenEdit(); else onOpen(line, modeFor(line.id), clearable, front !== line.id ? front : undefined); }}
          style={({ pressed }) => [styles.row, edited && styles.editedRow, pressed && styles.pressedRow]}>
          <View style={styles.message}>
            {!shown.filesOnly && <Text numberOfLines={1} style={[styles.text, edited && styles.editing]}>{text}</Text>}
            <QueuedFiles machineKey={chat.machineKey} files={shown.files} />
          </View>
        </Pressable>;
      })}
      {edit && !lines.some(line => line.id === edit.id) && <View key={`edit:${edit.id}`} style={[styles.row, styles.editedRow]}>
        <Icon name="pencil" size={14} color={theme.accent} />
        <Pressable accessibilityRole="button" accessibilityLabel={`${edit.text}, open edit`} onPress={onOpenEdit} style={styles.message}>
          {({ pressed }) => <>
            {!edit.filesOnly && <Text numberOfLines={1} style={[styles.text, pressed && styles.pressed, styles.editing]}>{edit.text}</Text>}
            <QueuedFiles machineKey={chat.machineKey} files={edit.files} />
          </>}
        </Pressable>
      </View>}
      {pendingLines.filter(line => !line.first).map(pendingRow)}
      {edit?.status && <Text style={styles.tag}>{edit.status}</Text>}
    </View>}
  </>;
});
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  list: { marginHorizontal: 6, marginBottom: 6, gap: 4 },
  line: { flexDirection: 'row', alignItems: 'center', gap: 8, minHeight: 20, marginBottom: 2 },
  paused: { flex: 1, color: theme.textTertiary, fontSize: font.meta },
  row: { flexDirection: 'row', alignItems: 'center', gap: 8, minHeight: size.hit, paddingHorizontal: 12, borderRadius: radius.md, backgroundColor: theme.fillSubtle },
  pressedRow: { backgroundColor: theme.fillControl },
  message: { flex: 1, minWidth: 0, gap: 4, paddingVertical: 5 },
  text: { color: theme.textSecondary, fontSize: font.meta },
  pressed: { color: theme.text },
  editing: { color: theme.textFaint },
  // The edited message's line takes the edit's tint, as its field does.
  editedRow: { backgroundColor: theme.accentSoft },
  tag: { color: theme.accent, fontSize: font.meta, fontWeight: '600' },
  action: { color: theme.text, fontSize: font.meta, fontWeight: '600' },
  disabled: { opacity: OPACITY.disabled },
});
