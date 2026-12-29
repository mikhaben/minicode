import { useCallback } from 'react';
import { Platform, StyleSheet, Text, View, ScrollView } from 'react-native';
import { useFocusEffect } from '@react-navigation/native';
import { appRelease, connectionTone, connectionWord, debugInfoText } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import { machineStatus } from '../app/hostRuntime';
import { useCopy } from '../chat/copy';
import type { HostControls } from '../app/AppNavigator';
import type { Routes } from '../app/types';
import { useDeviceIdentity } from '../data/deviceIdentity';
import { useSavedMachines, type SavedMachine } from '../data/machineList';
import { machineSystem, useMachineState } from '../data/machines';
import { useMachineWarnings } from '../data/machineWarnings';
import { font, lineHeight, space } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';
import { Group } from '../ui/Group';
import { Dot } from '../ui/LiveDot';
import { MachineIcon } from '../ui/MachineIcon';
import { HeaderButton, PageHeader, useScreenInsets } from '../ui/PageHeader';
import { Row } from '../ui/Row';
import { useAnnouncement } from '../ui/useAnnouncement';


function MachineRow({ machine, onOpen }: { machine: SavedMachine; onOpen: (machineId: string) => void }) {
  const view = useMachineState(machine.environmentId);
  const state = view ? view.row : { kind: 'disconnected' as const };
  const system = machineSystem(machine);
  const address = machine.baseUrl.replace(/^https?:\/\//, '');
  return <Row title={view?.name ?? machine.name} titleLead={<Dot tone={state ? connectionTone(state) : 'off'} />} {...(state ? { accessibilityValue: connectionWord(state) } : {})}
    subtitle={system ? `${system} · ${address}` : address} lead={<MachineIcon machineKey={machine.environmentId} size={20} />}
    chevron onPress={() => onOpen(machine.environmentId)} />;
}

/**
 * Settings → Machines (mockup `machinesPage`, app.js:364-367): this iPhone, then the machines it
 * paired directly (root D21), each with its icon, status dot, name, system and address, then Add
 * a machine. The status's word is on the machine's page.
 */
export function MachinesPage({ hosts, onOpen, onJobs, onPair, onDevice }: { hosts: HostControls; onOpen: (machineId: string) => void; onJobs?: (machineId: string) => void; onPair: (params: Routes['Pair']) => void; onDevice: () => void }) {
  const styles = useStyles(makeStyles);
  const { top, bottom } = useScreenInsets();
  const { markSeen } = useMachineWarnings();
  useFocusEffect(useCallback(() => { markSeen(); }, [markSeen]));
  const machines = useSavedMachines();
  const device = useDeviceIdentity();
  const { copied, copy } = useCopy();
  const pairing = hosts.recovery.state;
  useAnnouncement(hosts.message);
  useAnnouncement(pairing.message);
  return <View style={styles.page}>
    <ScrollView contentContainerStyle={[styles.content, { paddingTop: top, paddingBottom: bottom }]}>
      {hosts.message && <Text selectable accessibilityRole="alert" style={styles.message}>{hosts.message}</Text>}
      {pairing.message && <Text selectable accessibilityRole="alert" style={styles.message}>{pairing.message}</Text>}
      <Group first><Row title={device.name} icon={device.icon ?? 'phone'} chevron onPress={onDevice} /></Group>
      {machines.length > 0 && <View style={styles.gap}><Group>{machines.map(machine => <MachineRow key={machine.environmentId} machine={machine} onOpen={onOpen} />)}</Group></View>}
      {machines.length > 0 && onJobs && <View style={styles.gap}>
        <Group>
          <Row icon="terminal" title="Jobs" chevron onPress={() => onJobs(machines[0]!.environmentId)} />
        </Group>
      </View>}
      <View style={styles.gap}>
        <Group>
          <Row icon="qr" title={pairing.pending || pairing.credential ? 'Resume pairing' : 'Add a machine'} chevron onPress={() => onPair({ mode: 'add' })} />
        </Group>
      </View>
    </ScrollView>
    <PageHeader title="Machines" trailing={<HeaderButton icon={copied ? 'tick' : 'inspectCode'} label={copied ? 'Copied debug info' : 'Copy debug info'} onPress={() => copy(debugInfoText({
      app: 'Minicode', release: appRelease(), platform: `${Platform.OS} ${Platform.Version}`, device: device.name, at: Date.now(),
      machines: machines.map(machine => ({ name: machine.name, environmentId: machine.environmentId, baseUrl: machine.baseUrl, state: machine.state, system: machineSystem(machine), status: machineStatus(machine.environmentId), lastEvent: machine.history[0] })),
    }))} />} />
  </View>;
}
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  page: { flex: 1 },
  content: { flexGrow: 1, paddingHorizontal: 14 },
  gap: { marginTop: 14 },
  message: { color: theme.textTertiary, fontSize: font.meta, lineHeight: lineHeight.meta, marginHorizontal: 10, marginBottom: space.md },
});
