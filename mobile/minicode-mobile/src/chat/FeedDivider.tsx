import type { ReactNode } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import type { ThemeTokens } from '@minicode/theme';
import { font } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';


export function FeedDivider({ children, icon, failed = false, testID }: { children: string; icon?: ReactNode; failed?: boolean; testID?: string }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const line = failed ? [styles.line, { backgroundColor: `${theme.failed}38` }] : styles.line;
  return <View testID={testID} accessibilityRole="header" style={styles.row}>
    <View style={line} />
    <View style={styles.content}>{icon}<Text numberOfLines={1} style={failed ? [styles.label, { color: theme.failed }] : styles.label}>{children}</Text></View>
    <View style={line} />
  </View>;
}

// Approved mobile feed .divider: 12 pt gap and 4 pt horizontal inset.
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  row: { flexDirection: 'row', alignItems: 'center', gap: 12, marginHorizontal: 4, paddingVertical: 4 },
  line: { flex: 1, height: StyleSheet.hairlineWidth, backgroundColor: theme.fillHover },
  content: { flexDirection: 'row', alignItems: 'center', gap: 6, flexShrink: 1 },
  label: { flexShrink: 1, color: theme.textTertiary, fontSize: font.meta },
});
