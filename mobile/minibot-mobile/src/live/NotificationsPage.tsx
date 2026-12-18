import { Linking, Platform, StyleSheet, Text, View } from 'react-native';
import { useMachineIdentity } from '@minicode/client/react';
import { machineGlyph } from '@minicode/minibot';
import { ALERT_KEYS, ALERT_TITLES, anyAlert, pushRow, type PushTone } from '@minicode/core';
import { Group, Row } from '../settings/controls';
import { Button } from '../ui/Button';
import { Switch } from '../ui/Switch';
import { useToast } from '../ui/Toast';
import { type } from '../theme/type';
import { colors, themed } from '../theme/tokens';
import { usePhoneAlerts, usePushMachines } from './pushRows';
import { useRuntime } from './runtime';

export const PUSH_TONE: Record<PushTone, string> = themed(() => ({ bad: colors.attn, warn: colors.tone2, idle: colors.ink3 }));

const TITLES = { ...ALERT_TITLES, automations: 'Routines' };
const DEVICE = Platform.OS === 'android' ? 'This phone' : 'This iPhone';

/** What stops this phone, what alerts it, then every machine with its word. */
export function NotificationsPage() {
  const { alerts } = useRuntime(), { alerts: toggles, permission, failure, busy } = usePhoneAlerts(), { rows, turnOn } = usePushMachines(), toast = useToast();
  const live = permission === 'granted' && anyAlert(toggles) && !failure;
  const faulty = rows.some(row => { const { kind } = pushRow(row); return kind !== 'on' && kind !== 'loading' && kind !== 'connecting'; });
  const manage = () => { void alerts?.manage().then(next => {
    if (next === 'open-settings') Linking.openSettings().catch((error: unknown) => toast(`Couldn’t open Settings: ${error instanceof Error ? error.message : String(error)}`));
  }); };
  return <>
    {permission !== undefined && permission !== 'granted' && <View style={styles.card}>
      <Text style={styles.cardTitle}>{DEVICE} has notifications turned off</Text>
      <Text style={styles.cardBody}>You won’t be notified, even if you turn on notifications below.</Text>
      <View style={styles.cardAction}><Button small label="Manage notifications" disabled={busy} onPress={manage} /></View>
    </View>}
    <Group>
      {ALERT_KEYS.map(key => <Row key={key} title={TITLES[key]} end={<Switch label={TITLES[key]} value={toggles[key]} onChange={next => { void alerts?.setToggle(key, next); }} />} />)}
    </Group>
    {failure && <Text selectable accessibilityRole="alert" style={styles.failure}>{failure}</Text>}
    {live && (rows.length > 1 || faulty) && <Group title="Machines">
      {rows.map(row => <MachineRow key={row.machine.environmentId} row={row} onTurnOn={() => turnOn(row.machine.environmentId)} />)}
    </Group>}
  </>;
}
function MachineRow({ row, onTurnOn }: { row: ReturnType<typeof usePushMachines>['rows'][number]; onTurnOn(): void }) {
  const { machines } = useRuntime(), live = useMachineIdentity(machines, row.machine.environmentId), name = live.name ?? row.name;
  const shown = pushRow({ ...row, name });
  return <Row title={name} sub={shown.word || undefined} subColor={shown.tone && PUSH_TONE[shown.tone]} icon={machineGlyph(live.icon ?? row.machine.icon)} end={
    shown.kind === 'on' ? <Text style={styles.value}>On</Text> : shown.kind === 'off' ? <Button small variant="quiet" label="Turn on" onPress={onTurnOn} /> : undefined
  } />;
}
const styles = themed(() => StyleSheet.create({
  card: { borderRadius: 26, backgroundColor: colors.surface, padding: 18, gap: 4, marginBottom: 14 },
  cardTitle: { ...type.label, color: colors.ink },
  cardBody: { ...type.meta, color: colors.ink3 },
  cardAction: { alignSelf: 'flex-start', marginTop: 10 },
  value: { ...type.meta, color: colors.ink3 },
  failure: { ...type.meta, color: colors.attn, marginHorizontal: 14, marginTop: -12 },
}));
