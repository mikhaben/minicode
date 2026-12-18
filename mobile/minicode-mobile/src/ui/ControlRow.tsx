import { type ReactNode } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import type { ThemeTokens } from '@minicode/theme';
import { font, size } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Icon, type IconName } from './Icon';


/**
 * A grouped-list row that holds a control (mockup `.grow-row` with a seg or switch): optional
 * icon, title and the control on one line, the subtitle across the full line below. Unlike a
 * static `Row` it is not one accessibility element, so the control stays reachable.
 */
export function ControlRow({ title, subtitle, subtitleLines, subtitleColor, icon, lead, children }: { title: string; subtitle?: string; subtitleLines?: number; subtitleColor?: string; icon?: IconName; lead?: ReactNode; children?: ReactNode }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  return <View style={styles.row}>
    <View style={styles.top}>
      {(icon || lead) && <View style={styles.icon}>{lead ?? <Icon name={icon!} size={size.rowIcon} color={theme.textTertiary} />}</View>}
      <Text numberOfLines={1} style={styles.title}>{title}</Text>
      {children}
    </View>
    {subtitle ? <Text numberOfLines={subtitleLines} style={[styles.subtitle, icon || lead ? styles.under : undefined, subtitleColor ? { color: subtitleColor } : undefined]}>{subtitle}</Text> : null}
  </View>;
}
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  row: { justifyContent: 'center', gap: 4, minHeight: size.groupRow, paddingVertical: 10, paddingHorizontal: 14 },
  top: { flexDirection: 'row', alignItems: 'center', gap: 12 },
  icon: { width: 22, height: 22, alignItems: 'center', justifyContent: 'center' },
  title: { flex: 1, minWidth: 0, color: theme.text, fontSize: font.body, fontWeight: '500' },
  subtitle: { color: theme.textTertiary, fontSize: font.meta },
  /** Starts under the title: the icon's 22 pt and the 12 pt gap. */
  under: { paddingLeft: 34 },
});
