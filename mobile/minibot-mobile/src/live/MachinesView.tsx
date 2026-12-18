import { useState, useSyncExternalStore } from 'react';
import { Platform, Pressable, StyleSheet, Text, View } from 'react-native';
import type { NativeStackScreenProps } from '@react-navigation/native-stack';
import { buildLabel, formatClock, formatDate, HISTORY_PAGE, MACHINE_NAME_CHARS, MACHINE_STATUS_WORD, machineEventTitle, machineStatusText, meterTone, systemLabel, type MachineStatusKind, type MeterTone } from '@minicode/core';
import { cpuBars, machineGlyph, machineIconId, machineMeters, type MachineMeter } from '@minicode/minibot';
import type { CpuSample } from '@minicode/client';
import type { MachineStats } from '@minicode/protocol';
import { useMachineIdentity, useMachinePanel } from '@minicode/client/react';
import { useClock } from '@minicode/ui-native';
import { liveModals } from '../modals/modals';
import { Button } from '../ui/Button';
import { Icon } from '../ui/Icon';
import { colors, themed } from '../theme/tokens';
import { type } from '../theme/type';
import { Page, useLiveNavigation, useMachineStatus, useRuntime, type LiveRoutes } from './runtime';
import { Group, Row } from '../settings/controls';
import { StatePanel } from '../ui/StatePanel';
import type { SavedMachine } from '../app/preferences';

const TONE: Record<MeterTone, string> = themed(() => ({ normal: colors.chart, warm: colors.tone2, hot: colors.attn }));
const UNREAD: MachineMeter[] = [{ label: 'Memory', foot: '', tone: 'normal' }, { label: 'Disk', foot: '', tone: 'normal' }];
/** The desktop's monitor (stats-and-notices 07-island) stacked for the phone: CPU's number over its sample bars, then a meter tile for each GPU, memory and disk. */
function Monitor({ stats, samples, off }: { stats?: MachineStats; samples: readonly CpuSample[]; off?: string }) {
  const cpu = stats?.cpu, tone = TONE[cpu ? meterTone(cpu.usagePercent) : 'normal'], bars = cpuBars(cpu ? samples : []);
  return <View style={styles.monitor}>
    <View accessibilityLabel="CPU" style={styles.cpu}>
      <View style={styles.cpuLabel}><Icon name="cpu" size={15} color={colors.ink2} /><Text style={styles.cpuLabelText}>CPU</Text></View>
      <Text style={[styles.big, !cpu && styles.none]}>{cpu ? <>{Math.round(cpu.usagePercent)}<Text style={styles.bigUnit}>%</Text></> : '—'}</Text>
      <Text numberOfLines={1} style={styles.cpuSub}>{cpu ? `${cpu.model} · ${cpu.cores} cores` : ' '}</Text>
      <View accessibilityElementsHidden importantForAccessibility="no-hide-descendants" style={styles.bars}>{bars.map((height, index) => <View key={index} style={styles.track}>{height != null && <View style={[styles.bar, { height: `${height}%`, backgroundColor: index === bars.length - 1 ? tone : `${tone}6B` }]} />}</View>)}</View>
    </View>
    <View style={styles.meters}>{(stats ? machineMeters(stats) : UNREAD).map((meter, index) => <View key={index} accessibilityLabel={meter.label} style={[styles.meter, index > 0 && styles.meterLine]}>
      <View style={styles.meterTop}><View style={styles.meterText}><Text style={styles.meterLabel}>{meter.label}</Text>{meter.foot ? <Text numberOfLines={1} style={styles.meterFoot}>{meter.foot}</Text> : null}</View>
        <Text style={[styles.meterValue, meter.percent == null && styles.none]}>{meter.percent != null ? <>{Math.round(meter.percent)}<Text style={styles.meterUnit}>%</Text></> : '—'}</Text></View>
      <View accessible accessibilityRole="progressbar" accessibilityLabel={`${meter.label} used`} accessibilityValue={meter.percent == null ? undefined : { min: 0, max: 100, now: Math.round(meter.percent) }} style={styles.track6}><View style={[styles.fill, { width: `${meter.percent ?? 0}%`, backgroundColor: TONE[meter.tone] }]} /></View>
    </View>)}</View>
    {off && <Text style={styles.offText}>{off}</Text>}
  </View>;
}
export function MachineRow({ machine }: { machine: SavedMachine }) {
  const runtime = useRuntime(), navigation = useLiveNavigation(), { state } = useMachinePanel(runtime.host, runtime.machines, machine.environmentId);
  const name = state.backend?.name ?? state.description?.name ?? machine.name, icon = state.backend?.icon ?? machine.icon;
  const { kind } = useMachineStatus(machine);
  const address = machine.baseUrl.replace(/^https?:\/\//, '').replace(/\/$/, '');
  return <Pressable accessibilityRole="button" accessibilityLabel={`Open ${name}`} {...(kind ? { accessibilityValue: { text: MACHINE_STATUS_WORD[kind] } } : {})} style={({ pressed }) => [styles.row, pressed && styles.rowPressed]} onPress={() => navigation.push('Machine', { environmentId: machine.environmentId })}>
    <View style={styles.rowSymbol}><Icon name={machineGlyph(icon)} size={20} color={colors.ink2} /></View>
    <View style={styles.rowText}><View style={styles.rowTitle}><View style={[styles.dot, kind && DOT[kind]]} /><Text style={styles.rowName} numberOfLines={1}>{name}</Text></View><Text style={styles.rowSub} numberOfLines={1}>{[state.description && systemLabel(state.description), address].filter(Boolean).join(' · ')}</Text></View>
    <Icon name="chevron-right" size={16} color={colors.ink3} />
  </Pressable>;
}
/** One machine, as Minicode's phone draws it: Name, Icon, Status, System and Connection; Monitor and History on their own pages; then this phone's Disconnect. */
export function MachineScreen({ route }: NativeStackScreenProps<LiveRoutes, 'Machine'>) {
  const machine = useSavedMachine(route.params.environmentId);
  return machine ? <MachineDetail key={machine.environmentId} machine={machine} /> : <NotPaired title="Machine" />;
}
function useSavedMachine(environmentId: string) {
  const { machineList } = useRuntime();
  return useSyncExternalStore(machineList.subscribe, machineList.getSnapshot).machines.find(row => row.environmentId === environmentId);
}
function NotPaired({ title }: { title: string }) {
  return <Page title={title} scroll><StatePanel mood="sad" badge="unplug" title="This machine is no longer paired" /></Page>;
}
function MachineDetail({ machine }: { machine: SavedMachine }) {
  const runtime = useRuntime(), navigation = useLiveNavigation(), { state, panel } = useMachinePanel(runtime.host, runtime.machines, machine.environmentId);
  const [error, setError] = useState<string>();
  const name = state.backend?.name ?? state.description?.name ?? machine.name, icon = state.backend?.icon ?? machine.icon;
  const connection = runtime.machines.status(machine.environmentId), failure = connection.kind === 'failed' && connection.reason !== 'environment_offline' ? connection.message : undefined;
  const { kind, lastSeen } = useMachineStatus(machine), seen = lastSeen ?? state.seenAt;
  const status = kind && machineStatusText(kind, { startedAt: state.backend?.startedAt, lastSeen: seen, now: state.readAt });
  const unpaired = machine.state === 'disconnected' || (connection.kind === 'failed' && connection.reason === 'unpaired');
  const editable = state.online && !!panel && !state.busy, address = machine.baseUrl.replace(/^https?:\/\//, '').replace(/\/$/, '');
  async function disconnect() { if (await liveModals.openUntilClosed('confirm', { title: `Disconnect ${name}?`, body: 'This phone stops connecting until you pair again.', yes: 'Disconnect', danger: true })) await runtime.disconnect(machine.environmentId).catch(failure => setError(String(failure))); }
  function rename() { if (panel) void liveModals.open('rename', { label: 'Machine name', value: state.backend?.name ?? '', chars: MACHINE_NAME_CHARS, required: false, placeholder: state.description?.name ?? machine.name, onSave: next => panel.saveIdentity({ name: next }) }); }
  function pickIcon() { if (panel) void liveModals.open('machine-icon', { value: machineIconId(icon), onSave: next => panel.saveIdentity({ icon: next }) }); }
  const value = (text: string, chevron: boolean) => <View style={styles.value}><Text numberOfLines={1} style={styles.valueText}>{text}</Text>{chevron && <Icon name="chevron-right" size={14} color={colors.ink3} />}</View>;
  const push = <Icon name="chevron-right" size={14} color={colors.ink3} />;
  return <Page title={name} scroll lead={<Pressable accessibilityRole="button" accessibilityLabel="Change icon" accessibilityState={{ disabled: !editable }} disabled={!editable} onPress={pickIcon} style={({ pressed }) => [styles.headerIcon, pressed && styles.headerIconPressed]}><Icon name={machineGlyph(icon)} size={18} color={colors.ink} /></Pressable>}>
    <Group>
      <Row title="Name" onPress={editable ? rename : undefined} end={value(name, editable)} />
      <Row title="Icon" onPress={editable ? pickIcon : undefined} end={<View style={styles.value}><Icon name={machineGlyph(icon)} size={18} color={colors.ink2} />{editable && push}</View>} />
      <Row title="Status" end={<View style={styles.value}><View style={[styles.dot, kind && DOT[kind]]} /><Text numberOfLines={1} style={styles.valueText}>{status}</Text></View>} />
      {state.description && <Row title="System" end={value(systemLabel(state.description), false)} />}
      {state.description && <Row title="Backend build" end={value(buildLabel(state.release, state.description.build) ?? state.description.build, false)} />}
      <Row title="Connection" end={value(address, false)} />
    </Group>
    <Group>
      {state.online && <Row title="Monitor" icon="gauge" onPress={() => navigation.push('MachineMonitor', { environmentId: machine.environmentId })} end={push} />}
      <Row title="History" icon="history" onPress={() => navigation.push('MachineHistory', { environmentId: machine.environmentId })} end={push} />
    </Group>
    <Group>{unpaired ? <Row title="Connect again" icon="link" onPress={() => navigation.push('PairMachine', { environmentId: machine.environmentId })} end={push} />
      : <Row title="Disconnect" icon="unplug" color={colors.attn} onPress={() => { void disconnect(); }} />}</Group>
    {(error ?? state.error ?? failure) && <View style={styles.problem}><Text accessibilityRole="alert" style={styles.error}>{error ?? state.error ?? failure}</Text><Button label="Retry" small variant="quiet" onPress={() => { runtime.reconnect(machine.environmentId); panel?.retry(); }} /></View>}
  </Page>;
}
/** The machine's live monitor; its samples start when the page opens and go with it. */
export function MachineMonitorScreen({ route }: NativeStackScreenProps<LiveRoutes, 'MachineMonitor'>) {
  const runtime = useRuntime(), { state } = useMachinePanel(runtime.host, runtime.machines, route.params.environmentId);
  return <Page title="Monitor" scroll><Monitor stats={state.online ? state.stats : undefined} samples={state.samples} off={state.online && state.stats ? undefined : state.online ? 'Reading monitor…' : 'Machine is offline'} /></Page>;
}
/** This phone's events with one machine, newest first, a page at a time. */
export function MachineHistoryScreen({ route }: NativeStackScreenProps<LiveRoutes, 'MachineHistory'>) {
  const machine = useSavedMachine(route.params.environmentId), [shown, setShown] = useState(HISTORY_PAGE), [now] = useState(Date.now), clock = useClock();
  const live = useMachineIdentity(useRuntime().machines, route.params.environmentId);
  if (!machine) return <NotPaired title="History" />;
  if (!machine.history.length) return <Page title="History" scroll><StatePanel mood="empty" badge="history" title="No history yet" /></Page>;
  const older = Math.min(HISTORY_PAGE, machine.history.length - shown);
  return <Page title="History" scroll><Group>
    {machine.history.slice(0, shown).map((event, index) => <Row key={index} title={machineEventTitle(event, live.name ?? machine.name, Platform.OS === 'android' ? 'this phone' : 'this iPhone')} end={<Text style={styles.valueText}>{`${formatDate(event.at, now)}, ${formatClock(event.at, clock)}`}</Text>} />)}
    {older > 0 && <Row title={`Show ${older} older`} onPress={() => setShown(count => count + HISTORY_PAGE)} />}
  </Group></Page>;
}
const styles = themed(() => StyleSheet.create({
  row: { flexDirection: 'row', alignItems: 'center', gap: 12, minHeight: 66, paddingVertical: 10, paddingLeft: 12, paddingRight: 16 },
  rowPressed: { backgroundColor: colors.sunk2 },
  rowSymbol: { width: 40, height: 40, borderRadius: 13, backgroundColor: colors.sunk, alignItems: 'center', justifyContent: 'center' },
  rowText: { flex: 1, gap: 3, minWidth: 0 },
  rowTitle: { flexDirection: 'row', alignItems: 'center', gap: 7 },
  rowName: { ...type.label, fontSize: 15.5, flex: 1 },
  rowSub: { ...type.meta, fontSize: 13, lineHeight: 18 },
  dot: { width: 6, height: 6, borderRadius: 3, backgroundColor: colors.ink3 },
  dotOnline: { backgroundColor: colors.accent },
  dotConnecting: { backgroundColor: colors.tone2 },
  dotFailed: { backgroundColor: colors.attn },
  headerIcon: { width: 34, height: 34, borderRadius: 11, alignItems: 'center', justifyContent: 'center', backgroundColor: colors.sunk },
  headerIconPressed: { opacity: 0.7 },
  error: { ...type.meta, color: colors.attn },
  monitor: { gap: 8 },
  cpu: { padding: 18, paddingTop: 16, borderRadius: 26, borderWidth: 1, borderColor: colors.line, backgroundColor: colors.surface },
  cpuLabel: { flexDirection: 'row', alignItems: 'center', gap: 8 },
  cpuLabelText: { ...type.label, fontSize: 14, color: colors.ink2 },
  big: { ...type.body, marginTop: 14, fontSize: 60, lineHeight: 62, letterSpacing: -3.3 },
  bigUnit: { fontSize: 25, letterSpacing: -0.75, color: colors.ink3 },
  none: { color: colors.ink3 },
  cpuSub: { ...type.meta, fontSize: 13, color: colors.ink2 },
  bars: { flexDirection: 'row', gap: 3, height: 96, marginTop: 16 },
  track: { flex: 1, justifyContent: 'flex-end', overflow: 'hidden', borderRadius: 5, backgroundColor: colors.line },
  bar: { minHeight: 4, borderRadius: 5 },
  meters: { borderRadius: 22, borderWidth: 1, borderColor: colors.line, backgroundColor: colors.surface },
  meter: { gap: 10, paddingVertical: 14, paddingHorizontal: 16 },
  meterLine: { borderTopWidth: 1, borderColor: colors.line },
  meterTop: { flexDirection: 'row', alignItems: 'flex-end', gap: 12 },
  meterText: { flex: 1, minWidth: 0, gap: 2 },
  meterLabel: { ...type.meta, fontSize: 12 },
  meterValue: { ...type.body, fontSize: 24, lineHeight: 28, letterSpacing: -0.7 },
  meterUnit: { fontSize: 14, letterSpacing: 0, color: colors.ink3 },
  fill: { height: '100%', borderRadius: 6 },
  meterFoot: { ...type.meta, fontSize: 12, lineHeight: 16 },
  track6: { height: 6, overflow: 'hidden', borderRadius: 3, backgroundColor: colors.chart2 },
  value: { flexDirection: 'row', alignItems: 'center', gap: 7, flexShrink: 1, maxWidth: '62%' },
  valueText: { ...type.meta, fontSize: 14, color: colors.ink2, flexShrink: 1 },
  problem: { gap: 8, alignItems: 'flex-start' },
  offText: { ...type.meta, fontSize: 13, textAlign: 'center', marginTop: 4 },
}));
/** A status dot's color: on while live, warm on its way, red when it can't answer, the base grey once disconnected by choice. */
const DOT: Record<MachineStatusKind, { backgroundColor: string } | undefined> = themed(() => ({ online: styles.dotOnline, connecting: styles.dotConnecting, reconnecting: styles.dotConnecting, offline: styles.dotFailed, 'needs-pairing': styles.dotFailed, 'needs-sign-in': styles.dotFailed, 'sign-in-refused': styles.dotFailed, disconnected: undefined }));
