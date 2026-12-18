import type { ReactNode } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import type { ThemeTokens } from '@minicode/theme';
import { font } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';


export function FeedDivider({ children, icon, testID }: { children: string; icon?: ReactNode; testID?: string }) {
  const styles = useStyles(makeStyles);
  return <View testID={testID} accessibilityRole="header" style={styles.row}>
    <View style={styles.line} />
    <View style={styles.content}>{icon}<Text numberOfLines={1} style={styles.label}>{children}</Text></View>
    <View style={styles.line} />
  </View>;
}

// Approved mobile feed .divider: 12 pt gap and 4 pt horizontal inset.
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  row: { flexDirection: 'row', alignItems: 'center', gap: 12, marginHorizontal: 4, paddingVertical: 4 },
  line: { flex: 1, height: StyleSheet.hairlineWidth, backgroundColor: theme.fillHover },
  content: { flexDirection: 'row', alignItems: 'center', gap: 6, flexShrink: 1 },
  label: { flexShrink: 1, color: theme.textTertiary, fontSize: font.meta },
});
