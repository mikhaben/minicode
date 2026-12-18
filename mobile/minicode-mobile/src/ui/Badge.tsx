import type { ReactNode } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import type { ThemeTokens } from '@minicode/theme';
import { font, radius, size } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';


export function Badge({ label, tone = 'neutral', icon }: { label: number | string; tone?: 'needs' | 'working' | 'done' | 'neutral'; icon?: ReactNode }) {
  const styles = useStyles(makeStyles);
  if (!icon) return <Text numberOfLines={1} style={[styles.badge, styles[tone]]}>{label}</Text>;
  return <View style={[styles.row, styles[tone]]}>{icon}<Text numberOfLines={1} style={[styles.text, styles[tone], styles.clear]}>{label}</Text></View>;
}
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  badge: { minWidth: size.badge, height: size.badge, borderRadius: radius.xs, paddingHorizontal: 5, overflow: 'hidden', textAlign: 'center', fontSize: font.badge, fontWeight: '500', lineHeight: size.badge, fontVariant: ['tabular-nums'] },
  row: { flexDirection: 'row', alignItems: 'center', gap: 4, height: size.badge, borderRadius: radius.xs, paddingHorizontal: 5 },
  text: { fontSize: font.badge, fontWeight: '500', lineHeight: size.badge },
  clear: { backgroundColor: 'transparent' },
  needs: { color: theme.onState, backgroundColor: theme.needs },
  working: { color: theme.onState, backgroundColor: theme.working },
  done: { color: theme.onState, backgroundColor: theme.done },
  neutral: { color: theme.textSecondary, backgroundColor: theme.fillHover },
});
