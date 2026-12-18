import { StyleSheet, Text, View, type StyleProp, type ViewStyle } from 'react-native';
import type { ThemeTokens } from '@minicode/theme';
import { font } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';
import { Button } from '../ui/Button';

/** What an edit says once its message left the queue before the edit was saved. */
export const GONE_NOTICE = 'This message was sent before you saved, as it was. Your edit is still here.';

/**
 * What a queued message's edit says over its field, in its sheet or in the composer: the version
 * another device saved, to keep with Use newer or Keep mine (`conflict`), or else why the edit is
 * not held or its message no longer queued (`notice`); then why the last save didn't go through
 * (`error`).
 */
export function QueuedEditNotice({ conflict, notice, error, saving, onKeep, style }: {
  conflict: boolean; notice?: string; error?: string; saving: boolean; onKeep: (newer: boolean) => void; style?: StyleProp<ViewStyle>;
}) {
  const styles = useStyles(makeStyles);
  if (!conflict && !notice && !error) return null;
  return <View style={[styles.stack, style]}>
    {conflict ? <View accessibilityRole="alert" style={styles.conflict}>
      <Text style={styles.text}>Changed on another device</Text>
      <Button label="Use newer" disabled={saving} onPress={() => onKeep(true)} />
      <Button label="Keep mine" disabled={saving} onPress={() => onKeep(false)} />
    </View> : notice && <Text accessibilityRole="alert" style={styles.notice}>{notice}</Text>}
    {error && <Text accessibilityRole="alert" style={styles.error}>{error}</Text>}
  </View>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  stack: { gap: 8 },
  conflict: { flexDirection: 'row', alignItems: 'center', gap: 8 },
  text: { flex: 1, color: theme.textSecondary, fontSize: font.meta },
  notice: { color: theme.textSecondary, fontSize: font.meta },
  error: { color: theme.failed, fontSize: font.meta },
});
