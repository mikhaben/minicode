import { useEffect, useRef, useState, type ReactNode } from 'react';
import { Pressable, ScrollView, StyleSheet, Text, View } from 'react-native';
import { host } from '@minicode/host';
import type { NativeStackNavigationProp } from '@react-navigation/native-stack';
import { buildLabel, connectionStatusKind, connectionTone, machineStatusText, peerStatusLabel, RESET_TEXT } from '@minicode/core';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import type { HostControls } from '../app/AppNavigator';
import { useClient } from '../app/ClientContext';
import { reconnectMachine } from '../app/hostRuntime';
import { useClock } from '@minicode/ui-native';
import { MachineCapacity } from '../features/jobs/MachineCapacity';
import { useMinute } from '../features/automations/AutomationRow';
import { retryKey } from '../data/commands';
import type { Routes } from '../app/types';
import { errorMessage } from '../app/types';
import { addMachine, connectMachine, disconnectMachine, useSavedMachines } from '../data/machineList';
import { DEVICE_WORD, machineSystem, useConnection, useMachineStartedAt, useMachineState } from '../data/machines';
import { openSheet } from '../sheets/sheetContext';
import { font, lineHeight, radius, space } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { ErrorState } from '../ui/ErrorState';
import { Group } from '../ui/Group';
import { LiveDot } from '../ui/LiveDot';
import { MachineIcon } from '../ui/MachineIcon';
import { PageHeader, useScreenInsets } from '../ui/PageHeader';
import { Row } from '../ui/Row';
import { toast } from '../ui/Toast';
import { useAnnouncement } from '../ui/useAnnouncement';
import { UnsentCommands } from './MachineControls';


/**
 * One machine (mockup `machinePage`, app.js:369-384): its icon and name as the title; Name and Icon,
 * which live on the machine and change only while it is connected;
 * Status, System and Connection; Monitor while it is connected (machine monitor D09), then History,
 * which opens this iPhone's history with it on its own page (D118); Disconnect, red with a
 * confirmation, or Connect (part 3 I-D4); and its unsent commands. Status and the action rows say
 * what a connection banner would, so the page has none: Connect, Pair again, or Retry while it is offline.
 */
export function MachineScreen({ machineId, hosts, navigation }: {
  machineId: string; hosts: HostControls; navigation: NativeStackNavigationProp<Routes, 'Machine'>;
}) {
  const styles = useStyles(makeStyles);
  const { client, snapshot } = useClient();
  const theme = useTheme();
  const { top, bottom } = useScreenInsets();
  const clock = useClock();
  const saved = useSavedMachines().find(item => item.environmentId === machineId);
  const view = useMachineState(machineId);
  const connection = useConnection(machineId);
  const startedAt = useMachineStartedAt(machineId);
  const now = useMinute();
  const [error, setError] = useState<string>();
  const [working, setWorking] = useState(false);
  const mounted = useRef(true);
  useEffect(() => () => { mounted.current = false; }, []);
  useAnnouncement(error);
  if (!saved || !view) return <View style={styles.page}>
    <View style={[styles.page, { paddingTop: top }]}><ErrorState context="machine" error="This machine is no longer listed." /></View>
    <PageHeader title="Machine" />
  </View>;
  const { name, state, row } = view;

  async function disconnect() {
    setError(undefined);
    const work = client.machineWork(machineId);
    if (!await openSheet('disconnect-confirm', { name, ...(work.drafts + work.pending + work.uncertain + work.queued > 0 ? { work } : {}) })) return;
    setWorking(true);
    try {
      await disconnectMachine(machineId, client, { confirmed: true });
      toast({ text: `Disconnected from ${name}` });
    } catch (failure) { if (mounted.current) setError(String(failure instanceof Error ? failure.message : failure)); }
    finally { if (mounted.current) setWorking(false); }
  }

  // A reset machine's connection says which ids differ; the page says what to do about it.
  // The word says what the machine is; the reason it can't answer, when it gave one, goes under it.
  const detail = row?.kind === 'reset' ? RESET_TEXT : row?.kind === 'unpaired' ? `${name} unpaired this ${DEVICE_WORD}.` : row?.kind === 'offline' && connection && connection.status.kind !== 'connecting' ? peerStatusLabel(connection.status, clock) : undefined;
  const status = row && machineStatusText(connectionStatusKind(row), { ...(startedAt === undefined ? {} : { startedAt }), ...(row.kind === 'offline' && row.lastSeen !== undefined ? { lastSeen: row.lastSeen } : {}), now });
  const editable = state.kind === 'connected';
  /** Sends only the field that changed, so an icon pick never writes a name (root D30). */
  async function setIdentity(change: { name: string } | { icon: string }) {
    try { await host.call('backend.identity.set', change, { env: machineId }); }
    catch (failure) { toast({ text: `Couldn't save: ${errorMessage(failure)}` }); }
  }
  async function rename() {
    const next = await openSheet('rename', { title: name, label: 'Machine name' });
    if (next && next !== name) await setIdentity({ name: next });
  }
  async function pickIcon() {
    const icon = await openSheet('machine-icon', { machineKey: machineId });
    if (icon) await setIdentity({ icon });
  }
  const unsent = snapshot.outbox.filter(entry => entry.env === machineId).map(entry => {
    const retry = snapshot.outboxRetries.get(retryKey(machineId, entry.commandId));
    return { ...entry, pending: retry?.kind === 'pending', ...(retry?.kind === 'error' ? { retryError: retry.message } : {}) };
  });
  const actions: ReactNode[] = [];
  // A disconnect whose token delete failed stays `disconnecting` until it runs again (part 3 I-D4).
  if (saved.state === 'disconnecting') {
    actions.push(<Row key="disconnect" icon="unlink" title="Disconnect" danger disabled={working} onPress={() => { void disconnect(); }} />);
  } else if (state.kind === 'disconnected' || state.kind === 'unpaired') {
    actions.push(<Row key="connect" icon="link" title={state.kind === 'disconnected' ? 'Connect' : 'Pair again'} chevron disabled={working} onPress={() => connectMachine(machineId)} />);
  } else {
    if (state.kind === 'reset') actions.push(<Row key="add" icon="qr" title="Pair again" chevron disabled={working} onPress={addMachine} />);
    if (state.kind === 'offline') actions.push(<Row key="retry" icon="link" title="Retry" disabled={working} onPress={() => reconnectMachine(machineId)} />);
    actions.push(<Row key="disconnect" icon="unlink" title="Disconnect" danger disabled={working} onPress={() => { void disconnect(); }} />);
  }
  const system = machineSystem(saved);
  const welcome = connection?.status.kind === 'open' ? connection.status.welcome : undefined;
  const build = welcome ? buildLabel(welcome, welcome.build) : null;

  return <View style={styles.page}>
    <ScrollView contentContainerStyle={[styles.content, { paddingTop: top, paddingBottom: bottom }]}>
      <Group>
        <Row title="Name" value={name} chevron={editable} {...(editable ? { onPress: () => { void rename(); } } : {})} />
        <Row title="Icon" trailing={<MachineIcon machineKey={machineId} size={18} color={theme.textSecondary} />} chevron={editable} {...(editable ? { onPress: () => { void pickIcon(); } } : {})} />
        <Row title="Status" subtitle={detail} wrap {...(row && status ? { trailing: <LiveDot label={status} tone={connectionTone(row)} />, accessibilityLabel: `Status ${status}` } : { accessibilityLabel: 'Status' })} />
        {system ? <Row title="System" value={system} /> : null}
        {build ? <Row title="Backend build" value={build} /> : null}
        <Row title="Connection" value={saved.baseUrl.replace(/^https?:\/\//, '')} />
      </Group>
      {state.kind === 'connected' && <View style={styles.gap}><MachineCapacity machine={machineId} now={now} /></View>}
      <View style={styles.gap}><Group>
        {state.kind === 'connected' && <Row icon="gauge" title="Monitor" chevron onPress={() => navigation.push('MachineMonitor', { machineId })} />}
        {state.kind === 'connected' && <Row icon="terminal" title="Jobs" chevron onPress={() => navigation.push('Jobs', { machine: machineId })} />}
        <Row icon="clock" title="History" chevron onPress={() => navigation.push('MachineHistory', { machineId })} />
      </Group></View>
      {actions.length > 0 && <View style={styles.gap}><Group>{actions}</Group></View>}
      <UnsentCommands entries={unsent} online={state.kind === 'connected'} onRetry={id => { void client.retryOutbox(machineId, id); }} />
      {error && <Text selectable accessibilityRole="alert" style={styles.error}>{error}</Text>}
      {hosts.message && <Text selectable accessibilityRole="alert" style={styles.error}>{hosts.message}</Text>}
    </ScrollView>
    <PageHeader title={name} leading={<Pressable accessibilityRole="button" accessibilityLabel="Change icon" disabled={!editable} onPress={() => { void pickIcon(); }}
      style={({ pressed }) => [styles.icon, pressed && styles.iconPressed]}><MachineIcon machineKey={machineId} size={20} color={theme.text} /></Pressable>} />
  </View>;
}
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  page: { flex: 1 },
  content: { paddingHorizontal: 14 },
  gap: { marginTop: 14 },
  icon: { width: 34, height: 34, borderRadius: radius.sm, alignItems: 'center', justifyContent: 'center', backgroundColor: theme.fillHover },
  iconPressed: { opacity: OPACITY.pressed },
  error: { color: theme.textTertiary, fontSize: font.meta, lineHeight: lineHeight.meta, marginHorizontal: 10, marginTop: space.md },
});
