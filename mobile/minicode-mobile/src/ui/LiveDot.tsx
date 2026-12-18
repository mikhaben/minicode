import { memo } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import type { ConnectionTone } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import { font, radius } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';


/** The dot alone (mockup `.live-dot`), for a row that says its status elsewhere. */
export const Dot = memo(function Dot({ tone }: { tone: ConnectionTone }) {
  const styles = useStyles(makeStyles);
  return <View testID={`dot-${tone}`} style={[styles.dot, styles[tone]]} />;
});

/** A status word after its dot (mockup `.live-dot`). */
export const LiveDot = memo(function LiveDot({ label, tone }: { label: string; tone: ConnectionTone }) {
  const styles = useStyles(makeStyles);
  return <View style={styles.row}>
    <Dot tone={tone} />
    <Text numberOfLines={1} style={styles.label}>{label}</Text>
  </View>;
});
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  row: { flexDirection: 'row', alignItems: 'center', gap: 6 },
  dot: { width: 7, height: 7, borderRadius: radius.pill },
  on: { backgroundColor: theme.done },
  pending: { backgroundColor: theme.textTertiary },
  failed: { backgroundColor: theme.failed },
  off: { backgroundColor: theme.textFaint },
  label: { color: theme.textTertiary, fontSize: font.meta },
});
