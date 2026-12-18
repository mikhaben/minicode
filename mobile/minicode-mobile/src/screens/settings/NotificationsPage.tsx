import { Linking, StyleSheet, Text, View } from 'react-native';
import { ALERT_KEYS, ALERT_TITLES, anyAlert, type PushTone } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import { manageNotifications, setAlertToggle, usePhoneAlerts, usePushRows, type PushMachineRow } from '../../data/phoneAlerts';
import { font, lineHeight, radius, space } from '../../theme/type';
import { useStyles, useTheme } from '../../theme/ThemeProvider';
import { Button } from '../../ui/Button';
import { ControlRow } from '../../ui/ControlRow';
import { Group } from '../../ui/Group';
import { MachineIcon } from '../../ui/MachineIcon';
import { Switch } from '../../ui/Switch';
import { toast } from '../../ui/Toast';
import { useAnnouncement } from '../../ui/useAnnouncement';
import { SettingsPage } from './SettingsPage';

function openSettings() {
  Linking.openSettings().catch((error: unknown) => toast({ text: `Couldn't open Settings: ${error instanceof Error ? error.message : String(error)}` }));
}

/** Settings › Notifications: what stops this iPhone, what alerts it, then every machine with its word. */
export function NotificationsPage() {
  const styles = useStyles(makeStyles);
  const { alerts, permission, failure, busy } = usePhoneAlerts(), { rows, turnOn } = usePushRows();
  useAnnouncement(failure);
  const live = permission === 'granted' && anyAlert(alerts) && !failure;
  const faulty = rows.some(row => row.word && row.kind !== 'connecting');
  const manage = () => { void manageNotifications().then(next => { if (next === 'open-settings') openSettings(); }); };
  return <SettingsPage title="Notifications">
    {permission !== undefined && permission !== 'granted' && <View style={styles.card}>
      <Text style={styles.cardTitle}>This iPhone has notifications turned off</Text>
      <Text style={styles.cardBody}>You won’t be notified, even if you turn on notifications below.</Text>
      <View style={styles.cardAction}><Button variant="primary" small label="Manage notifications" loading={busy} onPress={manage} /></View>
    </View>}
    <Group first>
      {ALERT_KEYS.map(key => <ControlRow key={key} title={ALERT_TITLES[key]}><View><Switch label={ALERT_TITLES[key]} value={alerts[key]} onChange={on => setAlertToggle(key, on)} /></View></ControlRow>)}
    </Group>
    {failure && <Text selectable accessibilityRole="alert" style={styles.failure}>{failure}</Text>}
    {live && (rows.length > 1 || faulty) && <View style={styles.gap}><Group label="Machines">
      {rows.map(row => <MachineRow key={row.environmentId} row={row} onTurnOn={() => turnOn(row.environmentId)} />)}
    </Group></View>}
  </SettingsPage>;
}

function MachineRow({ row, onTurnOn }: { row: PushMachineRow; onTurnOn: () => void }) {
  const styles = useStyles(makeStyles);
  const tones = useTones();
  return <ControlRow title={row.name} lead={<MachineIcon machineKey={row.environmentId} size={20} />} subtitle={row.word || undefined} subtitleColor={row.tone && tones[row.tone]}>
    {row.kind === 'on' && <Text style={styles.value}>On</Text>}
    {row.kind === 'off' && <Button small label="Turn on" onPress={onTurnOn} />}
  </ControlRow>;
}

export function useTones(): Record<PushTone, string> {
  const theme = useTheme();
  return { bad: theme.failed, warn: theme.needs, idle: theme.textTertiary };
}
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  card: { borderRadius: radius.lg, backgroundColor: theme.fillSubtle, padding: space.lg, marginBottom: 14 },
  cardTitle: { color: theme.text, fontSize: font.body, fontWeight: '600' },
  cardBody: { color: theme.textTertiary, fontSize: font.meta, lineHeight: lineHeight.meta, marginTop: 4 },
  cardAction: { alignSelf: 'flex-start', marginTop: space.md },
  gap: { marginTop: 14 },
  value: { color: theme.textTertiary, fontSize: font.meta },
  failure: { color: theme.textTertiary, fontSize: font.meta, lineHeight: lineHeight.meta, marginHorizontal: 10, marginTop: space.md },
});
