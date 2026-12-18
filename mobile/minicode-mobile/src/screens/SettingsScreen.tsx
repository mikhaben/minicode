import { ScrollView, StyleSheet, Text, View } from 'react-native';
import { anyAlert, pushAttention } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import { useAppearance } from '../data/appearance';
import { useFeedIndexes } from '../data/homeFeed';
import { useSavedMachines } from '../data/machineList';
import { useInitialMachine, type MachineKey } from '../data/machines';
import { useMachineWarnings } from '../data/machineWarnings';
import { usePhoneAlerts, usePushRows } from '../data/phoneAlerts';
import { font, radius } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Group } from '../ui/Group';
import { PageHeader, useScreenInsets } from '../ui/PageHeader';
import { Row } from '../ui/Row';
import { useTones } from './settings/NotificationsPage';


export type SettingsPageName = 'device' | 'machines' | 'notifications' | 'appearance' | 'projects' | 'skills' | 'plugins' | 'mcp' | 'composer' | 'worktrees';

/**
 * Settings (mockup `settings`, app.js:310-322; root D28), in five
 * groups: Machines; the machine's own settings; Chat; this phone's
 * Notifications and Appearance; and Archived, counting every machine's archived projects and sessions. No row reads
 * one machine: the pages pick their machine.
 */
export function SettingsScreen({ onPage, onAccounts, onArchived }: { onPage: (page: SettingsPageName) => void; onAccounts: (machine: MachineKey) => void; onArchived: () => void }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const { top, bottom } = useScreenInsets();
  const { unseen } = useMachineWarnings();
  const accent = useAppearance().accent;
  // Accounts opens on the page's initial machine; its picker changes the route's machine there.
  const machine = useInitialMachine();
  return <View style={styles.page}>
    <ScrollView contentContainerStyle={[styles.content, { paddingTop: top, paddingBottom: bottom }]}>
      <Group first>
        <Row title="Machines" icon="server" chevron onPress={() => onPage('machines')}
          trailing={unseen ? <View accessible accessibilityLabel="Machines need attention" style={styles.warningDot} /> : undefined} />
      </Group>
      <View style={styles.gap}>
        <Group>
          {machine !== undefined && <Row title="Accounts" icon="user" chevron onPress={() => onAccounts(machine)} />}
          <Row title="Skills" icon="sparkles" chevron onPress={() => onPage('skills')} />
          <Row title="Plugins" icon="package" chevron onPress={() => onPage('plugins')} />
          <Row title="MCP servers" icon="mcp" chevron onPress={() => onPage('mcp')} />
          <Row title="Projects" icon="folder" chevron onPress={() => onPage('projects')} />
          <Row title="Worktrees" icon="branch" chevron onPress={() => onPage('worktrees')} />
        </Group>
      </View>
      <View style={styles.gap}>
        <Group><Row title="Chat" icon="message" chevron onPress={() => onPage('composer')} /></Group>
      </View>
      <View style={styles.gap}>
        <Group>
          <NotificationsRow onOpen={() => onPage('notifications')} />
          <Row title="Appearance" icon="candy" chevron onPress={() => onPage('appearance')} trailing={<View style={[styles.accent, { backgroundColor: accent ?? theme.accent }]} />} />
        </Group>
      </View>
      <View style={styles.gap}>
        <Group><ArchivedRow onArchived={onArchived} /></Group>
      </View>
    </ScrollView>
    <PageHeader title="Settings" />
  </View>;
}
/** Notifications with whether this iPhone gets any, and a dot when the page has something to say. */
function NotificationsRow({ onOpen }: { onOpen: () => void }) {
  const styles = useStyles(makeStyles);
  const tones = useTones();
  const { alerts, permission, failure } = usePhoneAlerts(), { rows } = usePushRows();
  const on = permission === 'granted' && anyAlert(alerts);
  const tone = permission === 'denied' || failure ? 'bad' : on ? pushAttention(rows) : undefined;
  return <Row title="Notifications" icon="bell" chevron onPress={onOpen} accessibilityValue={`${on ? 'On' : 'Off'}${tone ? ', needs attention' : ''}`}
    trailing={<View style={styles.notifications}>{tone && <View style={[styles.dot, { backgroundColor: tones[tone] }]} />}<Text style={styles.value}>{on ? 'On' : 'Off'}</Text></View>} />;
}
/** Archived with how many projects and sessions every paired machine has archived. */
function ArchivedRow({ onArchived }: { onArchived: () => void }) {
  const indexes = useFeedIndexes(useSavedMachines().filter(machine => machine.state === 'paired').map(machine => machine.environmentId));
  const archived = indexes.reduce((sum, index) => sum + index.getRowItems(true).length + index.getListedProjects().filter(project => project.archived).length, 0);
  return <Row title="Archived" icon="archive" chevron onPress={onArchived} value={String(archived)} />;
}
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  page: { flex: 1 },
  content: { paddingHorizontal: 14 },
  gap: { marginTop: 14 },
  accent: { width: 12, height: 12, borderRadius: radius.pill },
  notifications: { flexDirection: 'row', alignItems: 'center', gap: 7 },
  dot: { width: 7, height: 7, borderRadius: radius.pill },
  value: { color: theme.textTertiary, fontSize: font.meta },
  warningDot: { width: 7, height: 7, borderRadius: radius.pill, backgroundColor: theme.needs },
});
