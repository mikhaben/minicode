import { useMemo, useSyncExternalStore } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import type { QueuedSendView } from '@minicode/client';
import type { SessionSendParams } from '@minicode/protocol';
import { useClientCommands } from '../app/ClientContext';
import { useConnection, type MachineKey } from '../data/machines';
import { sentUploads } from './attachments/useUploads';
import { Button } from '../ui/Button';
import { useAnnouncement } from '../ui/useAnnouncement';
import { font, lineHeight, space } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';
import type { ThemeTokens } from '@minicode/theme';
import type { Accepted, WriteMethod } from '../data/commands';

const labels: Record<WriteMethod, string> = {
  'sessions.create': 'Session creation', 'sessions.fork': 'Fork chat', 'sessions.send': 'Message', 'sessions.steer': 'Steer message', 'sessions.queue': 'Queued message',
  'sessions.queue.remove': 'Queue removal', 'sessions.queue.resume': 'Queue resume', 'sessions.queue.move': 'Queue reorder',
  'sessions.queue.steer': 'Steer message', 'sessions.queue.forceSteer': 'Force steer', 'sessions.queue.update': 'Queued message edit', 'sessions.queue.hold': 'Queued message hold', 'sessions.queue.release': 'Queued message release',
  'sessions.editLastTurn': 'Edit', 'sessions.configure': 'Session settings',
  'sessions.compact': 'Compact request', 'sessions.approve': 'Approval', 'sessions.answer': 'Answer', 'sessions.cancel': 'Stop request',
  'sessions.nativeAgents.stop': 'Stop request', 'sessions.nativeAgents.message': 'Message', 'sessions.nativeAgents.approve': 'Approval', 'sessions.nativeAgents.answer': 'Answer',
  'sessions.usageLimit.update': 'Usage limit change', 'sessions.keepQuestionOpen': 'Question hold', 'sessions.update': 'Session change', 'sessions.delete': 'Session deletion',
  'sessions.removeDraft': 'Draft removal', 'sessions.setAgentMode': 'Operator change',
  'sessions.addObjective': 'Objective creation', 'sessions.updateObjective': 'Objective edit', 'sessions.removeObjective': 'Objective deletion',
};
/**
 * A command's state: "… pending…" while it travels (unless `pending` is false), then a refusal or an
 * unconfirmed delivery with Retry. A queued edit's release offers no Retry: its old receipt would
 * give back nothing held since, so the edit's Save or Cancel releases anew.
 */
export function OperationView({ operationKey, onAccepted, pending = true }: { operationKey: string; onAccepted?: (accepted: Accepted) => void; pending?: boolean }) {
  const styles = useStyles(makeStyles);
  const client = useClientCommands();
  const operation = useSyncExternalStore(client.subscribe, () => client.getSnapshot().operations.get(operationKey));
  useAnnouncement(operation?.kind === 'refused' ? operation.message : operation?.kind === 'uncertain' ? `${labels[operation.command.method]} delivery not confirmed. ${operation.message ?? ''}` : undefined);
  if (!operation || operation.kind === 'accepted' || (operation.kind === 'pending' && !pending)) return null;
  return <View style={styles.box}>
    <Text accessibilityRole={operation.kind === 'refused' ? 'alert' : undefined} selectable style={styles.text}>
      {operation.kind === 'pending' ? `${labels[operation.command.method]} pending…` : operation.kind === 'uncertain' ? `${labels[operation.command.method]} delivery not confirmed. ${operation.message ?? ''}` : operation.message}
    </Text>
    {operation.kind === 'uncertain' && operation.command.method !== 'sessions.queue.release' && <Button label="Retry original command" onPress={() => { void client.retry(operationKey).then(accepted => { if (accepted) onAccepted?.(accepted); }); }} />}
  </View>;
}
const NO_SENDS: readonly QueuedSendView[] = [];
const subscribeNothing = () => () => {};
export function useQueuedSends(machineKey: MachineKey, sessionId: string): readonly QueuedSendView[] {
  const sends = useClientCommands().queuedSends;
  const all = useSyncExternalStore(sends?.subscribe ?? subscribeNothing, () => sends?.getSnapshot() ?? NO_SENDS);
  return useMemo(() => {
    const mine = all.filter(send => send.environmentId === machineKey && send.sessionId === sessionId);
    return mine.length === all.length ? all : mine;
  }, [all, machineKey, sessionId]);
}
const restore = (params: SessionSendParams) => ({ text: params.text, attachments: sentUploads(params.attachments ?? []) });
const queuedWords: Partial<Record<QueuedSendView['phase'], string>> = { queued: 'Queued', held: 'Not sent. The conversation changed while this waited.' };
export function QueuedSendCard({ send }: { send: QueuedSendView }) {
  const styles = useStyles(makeStyles);
  const client = useClientCommands();
  const online = useConnection(send.environmentId)?.status.kind === 'open';
  const text = (send.params as SessionSendParams).text;
  const discard = () => client.discardQueued(send.environmentId, send.commandId, restore);
  const line = send.phase === 'refused' ? send.error ?? 'Not sent'
    : send.phase === 'uncertain' ? `Message delivery not confirmed. ${send.retryable ? send.error ?? '' : 'Too old to retry.'}`.trim()
    : queuedWords[send.phase];
  if (!line) return null;
  return <View accessibilityLabel={`${line}: ${text}`} style={styles.box}>
    <Text accessibilityRole={send.phase === 'refused' ? 'alert' : undefined} selectable style={styles.text}>{line}</Text>
    {send.phase === 'held' && <Button variant="primary" label="Send" disabled={!online} onPress={() => client.queuedSends?.send(send.commandId)} />}
    {send.phase === 'uncertain' && send.retryable && <Button label="Retry original command" disabled={!online} onPress={() => client.queuedSends?.send(send.commandId)} />}
    <Button label={send.phase === 'queued' ? 'Cancel' : send.phase === 'refused' ? 'Dismiss' : 'Discard'} onPress={discard} />
  </View>;
}
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({ box: { paddingHorizontal: space.lg, paddingVertical: space.sm }, text: { color: theme.textTertiary, fontSize: font.meta, lineHeight: lineHeight.meta } });
