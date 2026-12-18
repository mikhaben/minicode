import { useMemo, useState, useSyncExternalStore, type ReactNode } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { useHome, useMachine, useMascots, useReadAgentStatus } from '@minicode/minibot/react';
import { MACHINE_STATUS_WORD, turnsOfSession, type Turn } from '@minicode/core';
import { DEFAULT_SHAPE, agentStatus, agentStatusOverlay, conversationQueueable, conversationStatus, machineGlyph, resolveMachine, sessionReadFields, SHAPES, type AgentStatusView, type AgentTone } from '@minicode/minibot';
import type { ReadState, SessionRef } from '@minicode/client';
import { useMachineIdentity } from '@minicode/client/react';
import type { HostSession, MinibotProfile } from '@minicode/protocol';
import type { ModalContentProps } from '@minicode/modals';
import type { SavedMachine } from '../app/preferences';
import { HeaderChrome } from '../home/HeaderChrome';
import { FaceGlyph } from '../ui/FaceGlyph';
import { AgentStatus } from '../ui/AgentStatus';
import { FloatSurface } from '../ui/FloatSurface';
import { SessionFace } from './SessionFace';
import { Icon } from '../ui/Icon';
import { Radio } from '../settings/controls';
import { Sheet } from '../modals/Sheet';
import { liveModals, type HomeRef, type LiveModalDefs } from '../modals/modals';
import { colors, themed } from '../theme/tokens';
import { type } from '../theme/type';
import { useConnectionState, useHostStatus, useLease, useLiveNavigation, useMachineOpen, useMachineStatus, useRuntime, useScreenShown, useShownLease } from './runtime';
import { useSideSessions } from './sideSessions';

/** The chosen machine (D-MACHINE: the saved one while it is listed, else the first) and its bot's home lease. */
export function useMini() {
  const runtime = useRuntime(), machine = useMachine();
  const listed = useSyncExternalStore(runtime.machineList.subscribe, runtime.machineList.getSnapshot).machines;
  const saved = machine.kind === 'live' || machine.kind === 'stale' ? machine.value : machine.kind === 'error' ? machine.previous : undefined;
  const environmentId = saved === undefined ? null : resolveMachine(saved ?? null, listed.map(item => item.environmentId));
  const state = useHome(environmentId);
  const value = state.kind === 'live' || state.kind === 'stale' ? state.value : state.kind === 'error' ? state.previous : undefined;
  const ready = value?.kind === 'ready' ? value.home : undefined;
  const sessionId = ready?.sessionId, projectId = ready?.projectId, cwd = ready?.cwd;
  const home = useMemo<HomeRef | undefined>(() => environmentId && sessionId && projectId && cwd !== undefined ? { environmentId, sessionId, projectId, cwd } : undefined, [environmentId, sessionId, projectId, cwd]);
  const ref = useMemo<SessionRef | null>(() => home ? { environmentId: home.environmentId, sessionId: home.sessionId } : null, [home]);
  return { environmentId, machine, machines: listed, state, profile: value?.profile, home, ref };
}
/** The bot's name from its profile; "Mini", the product name, until the profile is read. */
export function useBotName() { return useMini().profile?.name ?? 'Mini'; }
/** The face the profile picked; a shape this build doesn't know shows the default. */
export function MiniFace({ profile, size, live = false, stateTone }: { profile?: MinibotProfile; size: number; live?: boolean; stateTone?: AgentTone }) {
  const shape = SHAPES.find(item => item.id === profile?.shape)?.id ?? DEFAULT_SHAPE;
  return <FaceGlyph size={size} live={live} stateTone={stateTone} shapeId={shape} color={profile?.color} />;
}
export function MachineChooser({ environmentId }: { environmentId: string }) {
  const { source, machineList, machines: access } = useRuntime();
  const machines = useSyncExternalStore(machineList.subscribe, machineList.getSnapshot).machines, live = useMachineIdentity(access, environmentId);
  if (machines.length < 2) return null;
  const saved = machines.find(item => item.environmentId === environmentId), name = live.name ?? saved?.name ?? environmentId;
  return <FloatSurface style={styles.machineGap}><Pressable accessibilityRole="button" accessibilityLabel={`Machine: ${name}`} style={styles.machine} onPress={() => { void liveModals.openUntilClosed('machine-choice', { selected: environmentId }).then(chosen => { if (chosen && chosen !== environmentId) void source.chooseMachine(chosen).catch(() => {}); }); }}>
    <Icon name={machineGlyph(live.icon ?? saved?.icon)} size={15} /><Text numberOfLines={1} style={[type.label, styles.machineName]}>{name}</Text><Icon name="chevrons-up-down" size={13} />
  </Pressable></FloatSurface>;
}
export function MachineSheet({ selected, resolve }: ModalContentProps<LiveModalDefs['machine-choice']> & LiveModalDefs['machine-choice']['props']) {
  const { machineList } = useRuntime();
  const machines = useSyncExternalStore(machineList.subscribe, machineList.getSnapshot).machines;
  return <Sheet title="Machine"><View style={styles.sheet}>
    {machines.map(machine => <MachineChoice key={machine.environmentId} machine={machine} selected={machine.environmentId === selected} onPress={() => resolve(machine.environmentId)} />)}
  </View></Sheet>;
}
/** A machine's row with the name and icon it gives itself now, falling back to those saved at pairing. */
function MachineChoice({ machine, selected, onPress }: { machine: SavedMachine; selected: boolean; onPress(): void }) {
  const live = useMachineIdentity(useRuntime().machines, machine.environmentId), { kind } = useMachineStatus(machine);
  return <Radio title={live.name ?? machine.name} {...(kind ? { sub: MACHINE_STATUS_WORD[kind] } : {})} icon={machineGlyph(live.icon ?? machine.icon)} selected={selected} onPress={onPress} />;
}
export function useTaskNavigation(current?: SessionRef) {
  const { home, ref } = useMini(), navigation = useLiveNavigation(), { source } = useRuntime();
  return async () => {
    const result = await liveModals.openUntilClosed('side-tasks', { home: home ?? null });
    const created = result && 'create' in result && home ? await liveModals.openUntilClosed('new-task', { home }) : undefined;
    const open = result && 'open' in result ? result.open : created;
    if (!open || (current?.environmentId === open.environmentId && current.sessionId === open.sessionId)) return;
    if (ref?.environmentId === open.environmentId && ref.sessionId === open.sessionId) navigation.popTo('Home');
    else {
      if (created) source.holdOpen('side', created);
      navigation.navigate('Conversation', open);
    }
  };
}
const QUIET = agentStatus({});
function HeaderStatus({ view, overlay, readOnly, scope }: { view: AgentStatusView; overlay?: ReturnType<typeof agentStatusOverlay>; readOnly?: boolean; scope: object }) {
  return <View style={styles.statusLine}>{overlay ? <Text numberOfLines={1} style={styles.status}>{overlay.label}</Text> : <AgentStatus view={view} size="line" scope={scope} />}{readOnly && !overlay && <Text style={styles.status}>· Read only</Text>}</View>;
}
function useHomeStatus(target: SessionRef) {
  const { source } = useRuntime();
  const state = useShownLease(useMemo(() => source.client.sessions.acquire(target, { view: 'chat', retention: 'transient' }), [source, target]), useScreenShown());
  const index = useLease(useMemo(() => source.client.indexes.acquire(target.environmentId), [source, target.environmentId]));
  const machine = useConnectionState(target.environmentId);
  const value = state.kind === 'live' || state.kind === 'stale' ? state.value : state.kind === 'error' ? state.previous : undefined;
  const row = index.rows.find(item => item.id === target.sessionId);
  const [group] = useState(() => { let previous: readonly Turn[] | undefined; return (session: HostSession['session']) => (previous = turnsOfSession(session, previous)); });
  const status = useMemo(() => conversationStatus(row, value, value ? group(value.session) : []), [row, value, group]);
  const view = useReadAgentStatus(status, sessionReadFields(row, value), target);
  const environmentId = target.environmentId, sessionId = target.sessionId;
  const scope = useMemo(() => ({ source, environmentId, sessionId }), [source, environmentId, sessionId]);
  const queueable = conversationQueueable(useHostStatus(environmentId), value, state.kind === 'stale');
  return { view, overlay: agentStatusOverlay(state, machine, queueable), scope };
}
export function HomeChrome({ target, profile, machine }: { target?: SessionRef | null; profile?: MinibotProfile; machine?: ReactNode }) {
  const navigation = useLiveNavigation();
  const side = useSideSessions(target), openTasks = useTaskNavigation();
  const insets = useSafeAreaInsets();
  return <>
    <View pointerEvents="none" style={[styles.fade, { height: Math.max(54, insets.top) }]} />
    {target ? <HomeHeader target={target} profile={profile} machine={machine} taskCount={side.rows.length} attention={side.rows.some(item => !item.online || item.row.needsInput || item.row.status === 'running')} onSettings={() => navigation.navigate('Settings')} onTasks={() => { void openTasks(); }} /> : <HeaderChrome name={profile?.name ?? 'Mini'} face={<MiniFace profile={profile} size={30} />} machine={machine} taskCount={side.rows.length} attention={false} onSettings={() => navigation.navigate('Settings')} onTasks={() => { void openTasks(); }} />}
  </>;
}
function HomeHeader({ target, profile, ...props }: { target: SessionRef; profile?: MinibotProfile } & Pick<Parameters<typeof HeaderChrome>[0], 'machine' | 'taskCount' | 'attention' | 'onSettings' | 'onTasks'>) {
  const { view, overlay, scope } = useHomeStatus(target);
  return <HeaderChrome {...props} name={profile?.name ?? 'Mini'} status={<HeaderStatus view={view} overlay={overlay} scope={scope} />} face={<MiniFace profile={profile} size={30} stateTone={overlay ? 'quiet' : view.tone} />} />;
}
function HomeBackFace({ target, profile }: { target: SessionRef; profile?: MinibotProfile }) {
  const { source } = useRuntime(), online = useMachineOpen(target.environmentId);
  const index = useLease(useMemo(() => source.client.indexes.acquire(target.environmentId), [source, target.environmentId]));
  const row = index.rows.find(item => item.id === target.sessionId) ?? {};
  const view = useReadAgentStatus(agentStatus(row), row, target);
  return <MiniFace profile={profile} size={30} stateTone={online ? view.tone : 'quiet'} />;
}
/** A side chat's header (polish mock, phone side chat): back to the bot, the chat's who pill, and the side chats pill. */
export function TaskChrome({ target, title, status: given, read, readOnly, onActions }: { target: SessionRef; title: string; status?: AgentStatusView; read?: ReadState<HostSession>; readOnly?: boolean; onActions?: () => void }) {
  const navigation = useLiveNavigation(), inset = useSafeAreaInsets();
  const { source } = useRuntime(), environmentId = target.environmentId, sessionId = target.sessionId;
  const index = useLease(useMemo(() => source.client.indexes.acquire(environmentId), [source, environmentId]));
  const shownValue = read?.kind === 'live' || read?.kind === 'stale' ? read.value : read?.kind === 'error' ? read.previous : undefined;
  const readStatus = useReadAgentStatus(given ?? QUIET, sessionReadFields(index.rows.find(item => item.id === sessionId), shownValue), target);
  const status = given && readStatus;
  const scope = useMemo(() => ({ source, environmentId, sessionId }), [source, environmentId, sessionId]);
  const { ref, profile } = useMini(), side = useSideSessions(ref), tasks = useTaskNavigation(target), mascots = useMascots(environmentId);
  const attention = side.rows.some(item => !item.online || item.row.needsInput || item.row.status === 'running'), machine = useConnectionState(environmentId);
  const hostStatus = useHostStatus(environmentId);
  const overlay = read ? agentStatusOverlay(read, machine, conversationQueueable(hostStatus, shownValue, read.kind === 'stale')) : undefined;
  return <>
    <View pointerEvents="none" style={[styles.fade, { height: Math.max(54, inset.top) }]} />
    <View testID="side-chat-header" pointerEvents="box-none" style={[styles.taskHeader, { top: Math.max(54, inset.top) }]}>
    <Pressable accessibilityRole="button" accessibilityLabel={`Back to ${profile?.name ?? 'Mini'}`} onPress={() => navigation.popTo('Home')}><FloatSurface style={styles.home}>{ref ? <HomeBackFace target={ref} profile={profile} /> : <MiniFace profile={profile} size={30} />}</FloatSurface></Pressable>
    <FloatSurface style={styles.whoGap}><Pressable accessibilityRole="button" accessibilityLabel={`${title}${status ? `, ${overlay?.label ?? status.work.label}` : ''}${readOnly && !overlay ? ' · Read only' : ''}`} accessibilityHint={onActions ? 'Opens conversation actions' : undefined} accessibilityState={{ disabled: !onActions }} disabled={!onActions} onPress={onActions} style={styles.who}><SessionFace sessionId={target.sessionId} mascot={mascots(target.sessionId)} size={28} stateTone={overlay ? 'quiet' : status?.tone} />
      <View style={styles.taskTitle}><Text numberOfLines={1} style={styles.title}>{title}</Text>{status && <HeaderStatus view={status} overlay={overlay} readOnly={readOnly} scope={scope} />}</View>
    </Pressable></FloatSurface>
    <View style={styles.spacer} />
    <Pressable accessibilityRole="button" accessibilityLabel={`Side chats, ${side.rows.length}`} onPress={() => { void tasks(); }}><FloatSurface style={styles.tasks}><Icon name="git-branch" size={15} /><Text style={type.label}>{side.rows.length}</Text>{attention && <View style={styles.attention} />}</FloatSurface></Pressable>
    </View>
  </>;
}
const styles = themed(() => StyleSheet.create({
  // Round-5 r5.css .ph::before fades only the status-bar strip, not the header row.
  fade: { position: 'absolute', top: 0, left: 0, right: 0, experimental_backgroundImage: `linear-gradient(${colors.bg} 60%, transparent)` },
  // polish mock `.whp .hd-st`: 12.5pt medium ink-2 beside a 14pt mark.
  statusLine: { flexDirection: 'row', alignItems: 'center', gap: 7, minWidth: 0 },
  status: { ...type.meta, fontSize: 12.5, lineHeight: 15.6, color: colors.ink2, flexShrink: 1 },
  // Round-5 r5.css .ph-top: floating pills, 10pt insets and 6pt gaps.
  taskHeader: { position: 'absolute', left: 10, right: 10, flexDirection: 'row', alignItems: 'center', gap: 6 },
  home: { width: 50, height: 50, alignItems: 'center', justifyContent: 'center' },
  whoGap: { flexShrink: 1, minWidth: 0 },
  who: { minHeight: 50, paddingVertical: 5, paddingLeft: 7, paddingRight: 16, flexDirection: 'row', alignItems: 'center', gap: 10 },
  taskTitle: { flexShrink: 1, minWidth: 0, gap: 1 },
  spacer: { flex: 1 },
  title: { ...type.label, fontSize: 15.5, lineHeight: 19.4, letterSpacing: -0.155 },
  tasks: { height: 50, paddingHorizontal: 16, flexDirection: 'row', alignItems: 'center', gap: 8 },
  attention: { position: 'absolute', right: 8, top: 8, width: 8, height: 8, borderRadius: 4, backgroundColor: colors.attn },
  machine: { height: 46, maxWidth: 170, paddingHorizontal: 14, flexDirection: 'row', alignItems: 'center', gap: 7 },
  machineName: { flexShrink: 1, fontSize: 14 }, machineGap: { flexShrink: 1, minWidth: 0 },
  sheet: { marginHorizontal: -8 },
}));
