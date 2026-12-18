import { useState } from 'react';
import { StyleSheet, Text } from 'react-native';
import { appRelease, buildLabel } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import { errorMessage } from '../../app/types';
import { saveDeviceIdentity, useDeviceIdentity, type IdentityChange, type MachineFailure } from '../../data/deviceIdentity';
import { openSheet } from '../../sheets/sheetContext';
import { font, lineHeight, space } from '../../theme/type';
import { useStyles, useTheme } from '../../theme/ThemeProvider';
import { Group } from '../../ui/Group';
import { Icon } from '../../ui/Icon';
import { Row } from '../../ui/Row';
import { toast } from '../../ui/Toast';
import { useAnnouncement } from '../../ui/useAnnouncement';
import { SettingsPage } from './SettingsPage';


/**
 * Machines → This iPhone (backend D241): the name and icon this iPhone pairs with, kept on the
 * phone and set on every paired machine that is connected. The machines that kept the old ones,
 * offline or refusing, are listed under the rows until the next change.
 */
export function DevicePage() {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const identity = useDeviceIdentity();
  const [saving, setSaving] = useState(false);
  const [failures, setFailures] = useState<readonly MachineFailure[]>([]);
  const icon = identity.icon ?? 'phone';
  const lines = failures.map(failure => `Not updated on ${failure.name}: ${failure.message}`);
  useAnnouncement(lines.join('\n') || undefined);
  async function save(change: IdentityChange) {
    setSaving(true);
    try { setFailures(await saveDeviceIdentity(change)); }
    catch (error) { toast({ text: errorMessage(error) }); }
    finally { setSaving(false); }
  }
  async function rename() {
    const next = await openSheet('rename', { title: identity.name, label: 'iPhone name' });
    if (next && next !== identity.name) await save({ name: next });
  }
  async function pickIcon() {
    const picked = await openSheet('machine-icon', { selected: icon });
    if (picked && picked !== icon) await save({ icon: picked });
  }
  const build = buildLabel(appRelease(), null);
  return <SettingsPage title="This iPhone">
    <Group first>
      <Row title="Name" value={identity.name} chevron disabled={saving} onPress={() => { void rename(); }} />
      <Row title="Icon" accessibilityLabel={`Icon ${icon}`} trailing={<Icon name={icon} size={18} color={theme.textSecondary} />} chevron disabled={saving} onPress={() => { void pickIcon(); }} />
      {build ? <Row title="App build" value={build} /> : null}
    </Group>
    {lines.map(line => <Text key={line} selectable accessibilityRole="alert" style={styles.failure}>{line}</Text>)}
  </SettingsPage>;
}
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  failure: { color: theme.textTertiary, fontSize: font.meta, lineHeight: lineHeight.meta, marginHorizontal: 10, marginTop: space.md },
});
