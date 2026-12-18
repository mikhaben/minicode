import { ActivityIndicator, StyleSheet, Text, View } from 'react-native';
import type { ThemeTokens } from '@minicode/theme';
import { font, lineHeight, space } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Button } from './Button';
import { useAnnouncement } from './useAnnouncement';


/**
 * An inline loading, empty or error line, with Retry when one is offered. Loading puts the spinner
 * on the line, before its text (D53's inline spinner).
 */
export function StateView({ message, loading = false, onRetry, actionLabel = 'Retry' }: { message: string; loading?: boolean; onRetry?: () => void; actionLabel?: string }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  useAnnouncement(onRetry && !loading ? message : undefined);
  const text = <Text accessibilityRole={onRetry ? 'alert' : undefined} selectable style={[styles.text, loading && styles.beside]}>{message}</Text>;
  return <View style={styles.box}>
    {loading ? <View style={styles.line}><ActivityIndicator color={theme.textTertiary} />{text}</View> : text}
    {onRetry && <View style={styles.action}><Button label={actionLabel} small onPress={onRetry} /></View>}
  </View>;
}
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  box: { padding: space.lg, gap: space.sm },
  line: { flexDirection: 'row', alignItems: 'center', gap: space.sm },
  text: { color: theme.textTertiary, fontSize: font.body, lineHeight: lineHeight.body },
  beside: { flexShrink: 1 },
  action: { alignItems: 'flex-start' },
});
