import { useState } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import { accountChangePreview, accountPickerRows, harnessTitle, loginDisplayName, type LoginView, type PlaceAction, type ProviderLogins } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import type { AccountsSnapshot } from '@minicode/protocol';
import { font, radius } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Button } from '../ui/Button';
import { HarnessLogo } from '../ui/HarnessLogo';
import { Icon } from '../ui/Icon';
import type { SheetContentProps } from './sheetContext';
import { SheetHeader } from './SheetHeader';
import { SheetRow } from './SheetRow';

export type AccountPickerProps = { view: ProviderLogins; login: LoginView; action: PlaceAction; snapshot?: AccountsSnapshot };
export type AccountPickerResult = { placeId: string; keepRunning: boolean };

/** Where a login goes, with what the change does said above its button; the same flow as MiniBot's picker. */
export function AccountPickerSheet({ view, login, action, snapshot, resolve }: SheetContentProps<'account-picker'>) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const rows = accountPickerRows(view, login, action, snapshot);
  const [selected, setSelected] = useState(rows.length === 1 ? rows[0]!.place.id : '');
  const [keep, setKeep] = useState(false);
  const preview = accountChangePreview(view, login, selected, action, keep);
  const verb = action === 'activate' ? 'Activate' : action === 'move' ? 'Move' : 'Park';
  const valid = rows.some(row => row.place.id === selected);
  const stops = preview.sessions > 0 && !keep;
  return <View>
    <SheetHeader title={`${verb} ${loginDisplayName(login, view.provider)}`} />
    {rows.map(row => <SheetRow key={row.place.id} title={harnessTitle(row.place.harness)} subtitle={row.detail} on={selected === row.place.id}
      lead={<HarnessLogo harness={row.place.harness} size={20} />} onPress={() => { setSelected(row.place.id); setKeep(false); }} />)}
    {valid && preview.lines.length > 0 && <View accessibilityRole="alert" style={styles.notice}>
      <Icon name="alert" size={16} color={stops ? theme.needs : theme.textTertiary} />
      <View style={styles.lines}>{preview.lines.map(line => <Text key={line} style={styles.line}>{line}</Text>)}</View>
    </View>}
    {valid && preview.sessions > 0 && preview.canKeepRunning && <View style={styles.choices}>
      <SheetRow title="Stop them" on={!keep} onPress={() => setKeep(false)} />
      <SheetRow title="Keep running" on={keep} onPress={() => setKeep(true)} />
    </View>}
    <View style={styles.action}>
      <Button label={stops ? `${verb} and stop ${preview.sessions}` : verb} variant={stops ? 'danger' : 'primary'} disabled={!valid} onPress={() => resolve({ placeId: selected, keepRunning: keep })} />
    </View>
  </View>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  notice: { flexDirection: 'row', alignItems: 'flex-start', gap: 10, marginTop: 12, padding: 14, borderRadius: radius.lg, backgroundColor: theme.fillSubtle },
  lines: { flex: 1, minWidth: 0, gap: 4 },
  line: { color: theme.textSecondary, fontSize: font.meta, lineHeight: 19 },
  choices: { marginTop: 8 },
  action: { marginTop: 12 },
});
