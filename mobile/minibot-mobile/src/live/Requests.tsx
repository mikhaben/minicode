import { useSyncExternalStore } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import { RequestActions } from '@minicode/ui-native';
import * as Haptics from 'expo-haptics';
import { HostError } from '@minicode/host';
import type { ClientWrite, CommandResult, QueuedSendView, SessionRef } from '@minicode/client';
import type { Attachment } from '@minicode/protocol';
import { useStoreSelector } from '@minicode/client/react';
import { isArchiveWorkingRefusal, type TurnRequest } from '@minicode/core';
import { queuedSendNote } from '@minicode/minibot';
import { Icon } from '../ui/Icon';
import { Button } from '../ui/Button';
import { useToast } from '../ui/Toast';
import { type } from '../theme/type';
import { colors, themed } from '../theme/tokens';
import { refKey } from '../app/source';
import { tokens, useLiveNavigation, useRuntime } from './runtime';

export function CommandStatus({ operation, onAccepted, retryContext }: { operation: string; onAccepted?(): void; retryContext?: string }) {
  const { source } = useRuntime();
  const toast = useToast();
  const result = useStoreSelector(source.client.commands, state => state.get(operation));
  if (result?.kind === 'refused' && isArchiveWorkingRefusal(result.error)) return null;
  const message = (error: unknown) => error instanceof Error ? error.message : String(error);
  async function retry() {
    const next = await source.client.commands.retry(operation);
    if (next.kind === 'accepted') onAccepted?.();
    if (next.kind === 'refused' && retryContext) toast(`${retryContext} · ${message(next.error)}`);
  }
  return result?.kind === 'pending' ? <Text style={type.meta}>Sending…</Text> : result?.kind === 'refused' || result?.kind === 'uncertain' ? <View>
    <Text accessibilityRole="alert" style={[type.body, { color: colors.attn }]}>{result.kind === 'uncertain' ? 'Outcome unknown. Retry uses the same command.' : message(result.error)}</Text>
    {result.kind === 'uncertain' && <Button small label="Retry same command" onPress={retry} />}
  </View> : null;
}
export function QueuedSendStatus({ target, send, open }: { target: SessionRef; send: QueuedSendView; open: boolean }) {
  const { source, drafts } = useRuntime();
  const sends = source.client.queuedSends;
  function discard() {
    const removed = sends?.discard(send.commandId);
    const params = removed?.params as { text?: string; attachments?: Attachment[] } | undefined;
    const draft = drafts.read(target);
    if (params?.text && !draft.text && !draft.files.length) drafts.change(target, params.text);
  }
  const alert = send.phase === 'refused' || send.phase === 'uncertain';
  return <View style={styles.queued}>
    <View style={styles.note}><Icon name={alert ? 'circle-alert' : 'clock'} size={13} color={alert ? colors.attn : colors.ink3} /><Text accessibilityRole={alert ? 'alert' : undefined} style={[type.meta, alert && { color: colors.attn }]}>{queuedSendNote(send)}</Text></View>
    {send.phase === 'held' && <Button small label="Send" disabled={!open} onPress={() => sends?.send(send.commandId)} />}
    {send.phase === 'uncertain' && send.retryable && <Button small label="Retry same command" disabled={!open} onPress={() => sends?.send(send.commandId)} />}
    {send.phase !== 'sending' && send.phase !== 'accepted' && <Button small label={send.phase === 'queued' ? 'Cancel' : send.phase === 'refused' ? 'Dismiss' : 'Discard'} onPress={discard} />}
  </View>;
}
const operationLabels: Record<string, string> = { send: 'Message', archive: 'Archive', stop: 'Stop', backgroundstop: 'Stop all work', delete: 'Delete', restore: 'Restore', request: 'Request reply', usageLimit: 'Usage limit' };
/** Uncertain commands stay reachable after the page that issued them closes, such as an archive whose
 * session just left Home. `except` is the conversation on screen, which shows its own; `skip` names
 * operations the hosting page already shows. */
export function UnconfirmedActions({ except, skip = [] }: { except?: SessionRef; skip?: readonly string[] }) {
  const { source, machineList } = useRuntime(), navigation = useLiveNavigation();
  const outcomes = useStoreSelector(source.client.commands, state => state);
  const machines = useSyncExternalStore(machineList.subscribe, machineList.getSnapshot).machines;
  const rows = [...outcomes].flatMap(([key, value]) => {
    const match = value.kind === 'uncertain' ? /^(\[.*?\]):([A-Za-z]+)/.exec(key) : null;
    if (!match || skip.includes(match[2]) || (except && match[1] === refKey(except))) return [];
    const [environmentId, sessionId] = JSON.parse(match[1]) as [string, string];
    const machine = machines.find(item => item.environmentId === environmentId)?.name ?? environmentId;
    return [{ key, operation: match[2], label: `${machine} · ${operationLabels[match[2]] ?? match[2]}`, target: { environmentId, sessionId } }];
  });
  if (!rows.length) return null;
  return <View accessibilityLabel="Unconfirmed actions" style={{ gap: 8, padding: 18 }}><Text style={type.label}>Unconfirmed actions</Text>{rows.map(row => <View key={row.key}>
    <Text style={type.meta}>{row.label}</Text>
    {row.operation === 'send' ? <Button small label="Open conversation to confirm" onPress={() => navigation.navigate('Conversation', row.target)} /> : <CommandStatus operation={row.key} retryContext={row.label} />}
  </View>)}</View>;
}
export function Requests({ target, request, enabled }: { target: SessionRef; request: TurnRequest; enabled: boolean }) {
  const { source, machines } = useRuntime();
  const id = request.kind === 'approval' ? request.requestId : request.question.requestId;
  const runId = request.runId;
  const key = `${refKey(target)}:request:${runId}:${id}`;
  const result = useStoreSelector(source.client.commands, state => state.get(key));
  const stale = result?.kind === 'refused' && result.error instanceof HostError && ['already_resolved', 'stale_run'].includes(result.error.wire?.reason ?? '');
  function complete(outcome: CommandResult<ClientWrite>) {
    if (outcome.kind === 'accepted') void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    else if (outcome.kind === 'refused' && outcome.error instanceof HostError && ['already_resolved', 'stale_run'].includes(outcome.error.wire?.reason ?? '')) source.client.sessions.retry(target, 'chat');
  }
  const live = () => machines.status(target.environmentId).kind === 'open';
  if (!runId) return <Text style={type.meta}>Request unavailable until refreshed.</Text>;
  const requestTokens = { ...tokens, foreground: colors.askInk, background: colors.ask, surface: colors.ask2, accent: colors.askInk, border: colors.ask2 };
  return <View style={styles.card}>
    <Text accessibilityRole="header" style={styles.title}>{request.kind === 'approval' ? request.title : request.question.title || 'Question'}</Text>
    {request.kind === 'approval' && request.command !== undefined && <Text selectable style={styles.command}>{request.command}</Text>}
    {!enabled && <Text style={styles.ink}>Request unavailable</Text>}
    <View style={styles.actions}><RequestActions request={request} answerKey={refKey(target)} pending={!enabled || stale || result?.kind === 'pending' || result?.kind === 'uncertain' || result?.kind === 'accepted'} tokens={requestTokens} radius={12} disabledOpacity={0.35} pressedOpacity={0.75}
    onApprove={decision => { if (!live()) return; void source.client.commands.execute(key, target.environmentId, 'sessions.approve', { sessionId: target.sessionId, requestId: id, runId, decision }).then(complete); }}
    onAnswer={reply => { if (!live()) return; void source.client.commands.execute(key, target.environmentId, 'sessions.answer', { sessionId: target.sessionId, requestId: id, runId, reply }).then(complete); }} /></View><CommandStatus operation={key} /></View>;
}

/** The desktop's live .ask card (apps/minibot-pc/src/styles/base.css .ask, r-xl 34). */
const styles = themed(() => StyleSheet.create({
  card: { padding: 16, gap: 12, borderRadius: 34, backgroundColor: colors.ask },
  title: { ...type.title, color: colors.askInk },
  command: { ...type.mono, color: colors.askInk },
  ink: { ...type.body, color: colors.askInk },
  actions: { marginTop: 4 },
  queued: { alignItems: 'flex-end', gap: 6 },
  note: { flexDirection: 'row', alignItems: 'center', gap: 4 },
}));
