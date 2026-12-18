import { useEffect, useMemo, useState } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { harnessTitle, resolveModelAvailability, sessionDisplayTitle, type EffectiveModel, type HarnessId } from '@minicode/core';
import type { ModalContentProps } from '@minicode/modals';
import type { SessionRef } from '@minicode/client';
import type { CommandReceipt } from '@minicode/protocol';
import { failureCopy, resolveAgentDraft, rowModel, sessionTone, sideChatAgent } from '@minicode/minibot';
import { useAgentStatus, useHome, useMinibotSource } from '@minicode/minibot/react';
import { NewTaskForm } from '../tasks/NewTaskForm';
import { refKey } from '../app/source';
import { liveModals, type LiveModalDefs } from '../modals/modals';
import { useMachineAgents } from './agent';
import { Sheet } from '../modals/Sheet';
import { TaskRow } from '../tasks/TaskRow';
import { Button } from '../ui/Button';
import { Icon } from '../ui/Icon';
import { type } from '../theme/type';
import { colors, themed } from '../theme/tokens';
import { CommandStatus } from './Requests';
import { useLease, useMachineOpen, useRuntime } from './runtime';
import { useSideSessions, type SideSession } from './sideSessions';

export function SideTasksSheet({ home, resolve }: ModalContentProps<LiveModalDefs['side-tasks']> & LiveModalDefs['side-tasks']['props']) {
  const ref = useMemo(() => home ? { environmentId: home.environmentId, sessionId: home.sessionId } : null, [home]);
  const { rows, loading, errors } = useSideSessions(ref);
  return <Sheet title="Side chats"><View style={styles.rows}>
    {errors.map(error => <Text key={error} accessibilityRole="alert" style={type.meta}>{error}</Text>)}
    {rows.map(item => <SideTaskRow key={JSON.stringify(item.target)} item={item} onPress={() => resolve({ open: item.target })} />)}
    {!rows.length && <Text style={styles.empty}>{loading ? 'Loading side chats…' : 'No side chats yet.'}</Text>}
    {home && <Pressable accessibilityRole="button" onPress={() => resolve({ create: true })} style={styles.create}><View style={styles.plus}><Icon name="plus" /></View><Text style={type.label}>New side chat</Text></Pressable>}
  </View></Sheet>;
}
export function SideTaskRow({ item, onPress }: { item: SideSession; onPress(): void }) {
  const source = useMinibotSource(), { environmentId, sessionId } = item.target;
  const [warm] = useState(() => { let release: (() => void) | undefined; return (next?: () => void) => { release?.(); release = next; }; });
  useEffect(() => () => warm(), [warm]);
  const scope = useMemo(() => ({ source, environmentId, sessionId }), [source, environmentId, sessionId]);
  const { view, read } = useAgentStatus({ target: item.target, row: item.row });
  const settled = !item.online || read.kind === 'stale' || read.kind === 'error';
  const notice = read.kind === 'error' ? failureCopy(read.message, item.machine).title : !item.online ? 'Offline · read-only'
    : read.kind === 'stale' ? read.cause === 'saved' ? 'Saved · read-only' : read.cause === 'offline' ? 'Offline · read-only' : 'Read only' : undefined;
  return <TaskRow title={sessionDisplayTitle(item.row.title, item.row.harness as HarnessId)} detail={`${item.machine}${notice ? ` · ${notice}` : ''}`} status={view} statusScope={scope} settled={settled} tone={sessionTone(item.target.sessionId)}
    onPressIn={() => { const lease = source.client.sessions.acquire(item.target, { view: 'chat', retention: 'transient' }); warm(() => lease.release()); }}
    onPressOut={() => { setTimeout(warm, 0); }}
    onPress={() => { source.holdOpen('side', item.target); warm(); onPress(); }} />;
}
/** D-SIDE: an ordinary session in the home project, with the profile's side chat agent (backend D358), else the home session's, and the home's access. */
export function NewTaskSheet({ home, resolve }: ModalContentProps<LiveModalDefs['new-task']> & LiveModalDefs['new-task']['props']) {
  const { source, drafts } = useRuntime(), open = useMachineOpen(home.environmentId);
  const index = useLease(useMemo(() => source.client.indexes.acquire(home.environmentId), [source, home.environmentId]));
  const agent = index.rows.find(row => row.id === home.sessionId);
  const agents = useMachineAgents(home.environmentId, home.projectId);
  const state = useHome(home.environmentId), profile = state.kind === 'live' || state.kind === 'stale' ? state.value.profile : state.kind === 'error' ? state.previous?.profile : undefined;
  const [text, setText] = useState(() => drafts.side.read(home.environmentId));
  const key = `${refKey(home)}:side`;
  const [created, setCreated] = useState<SessionRef>();
  const [picks, setPicks] = useState<EffectiveModel[]>([]);
  const preferred = agent && { ...sideChatAgent(profile, agent), runtimeMode: agent.runtimeMode === 'unknown' ? 'supervised' as const : agent.runtimeMode };
  const decision = agents && preferred && resolveAgentDraft(agents, picks[0] ?? preferred, picks.slice(1));
  const effective = decision?.kind === 'chosen' ? decision.effective : undefined;
  useEffect(() => {
    if (!created) return;
    const lease = source.client.sessions.acquire(created, { view: 'chat', retention: 'transient' });
    return () => lease.release();
  }, [source, created]);
  async function start() {
    if (!effective || !open) return;
    const outcome = await source.client.commands.execute(key, home.environmentId, 'sessions.create', { projectId: home.projectId, ...effective, initialMessage: { text: text.trim() } });
    if (outcome.kind === 'accepted') opened(outcome.value.sessionId);
  }
  function opened(sessionId: string) { const ref = { environmentId: home.environmentId, sessionId }; setCreated(ref); drafts.side.change(home.environmentId, ''); resolve(ref); }
  return <Sheet title="New side chat">
    <CommandStatus operation={key} onAccepted={() => { const done = source.client.commands.getSnapshot().get(key); if (done?.kind === 'accepted') opened((done.value as CommandReceipt).sessionId); }} />
    {decision?.kind === 'empty' && <><Text accessibilityRole="alert" style={styles.alert}>No models available</Text>{decision.failures.map(failure => <Text key={failure.harness} style={styles.alert}>{harnessTitle(failure.harness)}: {failure.message}</Text>)}<Button label="Retry" onPress={() => agents?.retry()} /></>}
    {decision?.kind === 'readFailed' && <><Text accessibilityRole="alert" style={styles.alert}>{decision.message}</Text><Button label="Retry" onPress={() => agents?.retry()} /></>}
    <Button label={rowModel(agents, effective)?.name ?? 'Choose model'} disabled={!open} variant="quiet" onPress={() => {
      void liveModals.openUntilClosed('model-picker', { environmentId: home.environmentId, projectId: home.projectId, title: 'Model', selected: effective }).then(model => {
        if (!model || !agents) return;
        const pick = resolveModelAvailability({ ...agents.available, selection: { kind: 'pick', preference: { harness: model.harness, model: model.id },
          access: preferred?.runtimeMode ?? 'supervised' } }).selection;
        if (pick.kind === 'chosen') setPicks(previous => [pick.effective, ...previous.filter(item => item.harness !== model.harness || item.model !== model.id)]);
      });
    }} />
    <NewTaskForm text={text} disabled={!effective || !open} onText={value => { drafts.side.change(home.environmentId, value); setText(value); }} onStart={() => { void start(); }} />
  </Sheet>;
}
export function ConversationActions({ title, detail, enabled, stoppable, archivable, resolve }: ModalContentProps<LiveModalDefs['conversation-actions']> & LiveModalDefs['conversation-actions']['props']) {
  return <Sheet title={title}><View testID="conversation-actions" style={styles.actions}>
    <Text style={type.meta}>{detail}</Text>
    {archivable && <Button label="Archive" variant="quiet" disabled={!enabled} onPress={() => resolve('archive')} />}
    <Button label="Stop" variant="quiet" disabled={!enabled || !stoppable} onPress={() => resolve('stop')} />
  </View></Sheet>;
}
const styles = themed(() => StyleSheet.create({
  alert: { ...type.body, color: colors.attn },
  rows: { marginHorizontal: -8, gap: 2 },
  actions: { gap: 12 },
  empty: { ...type.body, padding: 12 },
  create: { minHeight: 56, paddingVertical: 8, paddingHorizontal: 12, borderRadius: 20, flexDirection: 'row', alignItems: 'center', gap: 12 },
  plus: { width: 38, height: 38, borderRadius: 13, backgroundColor: colors.sunk, alignItems: 'center', justifyContent: 'center' },
}));
