import { useState } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import { effortLevelLabel } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import type { AgentModel } from '@minicode/protocol';
import { selectSettings, settingsFor, toggleSettings } from '../features/sessionOptions';
import { font, size } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { GroupLabel } from '../ui/GroupLabel';
import { Icon } from '../ui/Icon';
import { Switch } from '../ui/Switch';
import { SheetHeader } from './SheetHeader';
import { SheetRow } from './SheetRow';
import type { SheetContentProps } from './sheetContext';


export type EffortSheetProps = { model: AgentModel; settings: Record<string, string>; onChange: (settings: Record<string, string>) => void };

export function EffortSheet({ model, settings, onChange, resolve }: SheetContentProps<'effort'>) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const [values, setValues] = useState(() => settingsFor(model, settings));
  const [effort, ...others] = selectSettings(model);
  const toggles = toggleSettings(model);
  const change = (next: Record<string, string>) => { setValues(next); onChange(next); };
  const pick = (id: string, value: string) => { change({ ...values, [id]: value }); if (others.length === 0) resolve(true); };
  return <View>
    <SheetHeader title={effort?.label ?? 'Effort'} />
    {toggles.map(setting => <View key={setting.id} style={styles.toggle}>
      {setting.id === 'fast' ? <View style={styles.lead}><Icon name="flash" size={size.icon} color={theme.text} /></View> : null}
      <Text numberOfLines={1} style={styles.toggleLabel}>{setting.label}</Text>
      <Switch label={setting.label} value={values[setting.id] === 'true'} onChange={on => change({ ...values, [setting.id]: String(on) })} />
    </View>)}
    {toggles.length > 0 && effort ? <View style={styles.line} /> : null}
    {effort?.options.map(option => <SheetRow key={option.value} title={effortLevelLabel(effort.id, option.value, option.label)} on={values[effort.id] === option.value} onPress={() => pick(effort.id, option.value)} />)}
    {others.map(setting => <View key={setting.id}>
      <GroupLabel value={setting.label} />
      {setting.options.map(option => <SheetRow key={option.value} title={option.label} on={values[setting.id] === option.value} onPress={() => pick(setting.id, option.value)} />)}
    </View>)}
  </View>;
}
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  toggle: { flexDirection: 'row', alignItems: 'center', gap: 14, minHeight: size.sheetRow, paddingVertical: 6, paddingHorizontal: 10 },
  lead: { width: 24, height: 24, alignItems: 'center', justifyContent: 'center' },
  toggleLabel: { flex: 1, minWidth: 0, color: theme.text, fontSize: font.rowTitleSmall, fontWeight: '600' },
  line: { height: 1, marginVertical: 6, marginHorizontal: 10, backgroundColor: theme.strokeSeparator },
});
