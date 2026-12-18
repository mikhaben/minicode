import { StyleSheet, Text, View } from 'react-native';
import type { OutboxEntry } from '@minicode/host';
import type { ThemeTokens } from '@minicode/theme';
import { font, lineHeight, space } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';
import { Group } from '../ui/Group';
import { Row } from '../ui/Row';
import { useAnnouncement } from '../ui/useAnnouncement';


export type UnsentCommand = OutboxEntry & { pending: boolean; retryError?: string };
/**
 * Commands the machine never confirmed (D80, mobile-app D32), each retried under its original id
 * once the machine can take it (`online`).
 */
export function UnsentCommands({ entries, online, onRetry }: { entries: readonly UnsentCommand[]; online: boolean; onRetry: (commandId: string) => void }) {
  const styles = useStyles(makeStyles);
  useAnnouncement(entries.map(entry => entry.retryError).filter(Boolean).join('\n') || undefined);
  if (entries.length === 0) return null;
  return <View>
    <Group label="Unsent commands">
      {entries.map(entry => <Row key={entry.commandId} icon="undo" title={`Retry ${entry.method}`} subtitle={`${entry.state} · ${entry.commandId}`}
        disabled={entry.pending || !online} onPress={() => onRetry(entry.commandId)} />)}
    </Group>
    {entries.map(entry => entry.retryError ? <Text key={entry.commandId} selectable accessibilityRole="alert" style={styles.note}>{entry.retryError}</Text> : null)}
  </View>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  note: { color: theme.textTertiary, fontSize: font.meta, lineHeight: lineHeight.meta, marginHorizontal: 10, marginTop: space.md },
});
