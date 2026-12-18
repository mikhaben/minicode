import { type ReactNode } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import type { HarnessId } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import type { MachineKey } from '../data/machines';
import { font, size } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { HarnessLogo } from './HarnessLogo';
import { Icon, type IconName } from './Icon';
import { MachineIcon } from './MachineIcon';


/** A glyph's box at the label's text size, as ScopeLabel draws its icons beside its text. */
const GLYPH = font.meta;
/** A harness logo beside 13 pt text; its SVG pads the glyph, so its box is larger than the text. */
const LOGO = size.metaLogo;

type GroupLabelIcon = { harness: HarnessId } | { machine: MachineKey } | { glyph: IconName };

/**
 * The label over a group or a sheet's section (mockup `.gl`, `.sh-l`): its value in the label color
 * at the size of an action beside it, such as Accounts' "+ Add login", after an optional harness
 * logo, machine icon or glyph scaled to the text, with that optional action at the end. `first` sits it closer to the
 * page header; `accessibilityLabel` is for a value VoiceOver should read otherwise.
 */
export function GroupLabel({ value, icon, trailing, first = false, accessibilityLabel }: {
  value: string; icon?: GroupLabelIcon; trailing?: ReactNode; first?: boolean; accessibilityLabel?: string;
}) {
  const styles = useStyles(makeStyles);
  return <View style={[styles.label, first && styles.first]}>
    {icon && <LabelIcon icon={icon} />}
    <Text accessibilityRole="header" accessibilityLabel={accessibilityLabel} style={styles.value}>{value}</Text>
    {trailing}
  </View>;
}
function LabelIcon({ icon }: { icon: GroupLabelIcon }) {
  const theme = useTheme();
  if ('harness' in icon) return <HarnessLogo harness={icon.harness} size={LOGO} color={theme.textTertiary} />;
  if ('machine' in icon) return <MachineIcon machineKey={icon.machine} size={GLYPH} color={theme.textTertiary} />;
  return <Icon name={icon.glyph} size={GLYPH} color={theme.textTertiary} />;
}
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  label: { flexDirection: 'row', alignItems: 'center', gap: 6, marginTop: 22, marginBottom: 8, marginHorizontal: 10 },
  first: { marginTop: 6 },
  value: { flex: 1, color: theme.textTertiary, fontSize: font.meta, fontWeight: '500' },
});
