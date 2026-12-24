import { memo } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import type { TurnFoot } from '@minicode/core';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import { font } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Icon } from '../ui/Icon';
import { useChat } from './chatContext';
import { useCopy } from './copy';
import { FootOrb, type TurnOrb } from './EndOrb';
import type { AgentTurnView } from './turns';

const ICON = 15;

export const TurnFooter = memo(function TurnFooter({ turn, foot, copyText, noteId, orb, history }: {
  turn: AgentTurnView; foot: TurnFoot; copyText: string; noteId?: string; orb?: TurnOrb;
  history?: { expanded: boolean; label: string; toggle: () => void };
}) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const chat = useChat();
  const { copied, copy } = useCopy();
  const noteBlockId = turn.noteBlockId;
  const toggleNote = noteBlockId && copyText ? () => chat.note({ sessionId: chat.sessionId, blockId: noteBlockId, text: copyText, ...(noteId ? { noteId } : {}) }) : undefined;
  return <View testID="turn-footer" style={styles.row}>
    {orb && <FootOrb turn={turn} orb={orb} />}
    {copyText ? <Pressable accessibilityRole="button" accessibilityLabel={copied ? 'Copied' : 'Copy'} hitSlop={8} onPress={() => copy(copyText)} style={({ pressed }) => pressed && styles.pressed}>
      <Icon name={copied ? 'tick' : 'copy'} size={ICON} color={theme.textTertiary} />
    </Pressable> : null}
    {toggleNote && <Pressable accessibilityRole="button" accessibilityLabel={noteId ? 'Remove from notes' : 'Add to notes'} hitSlop={8} onPress={toggleNote} style={({ pressed }) => pressed && styles.pressed}>
      <Icon name={noteId ? 'noteRemove' : 'note'} size={ICON} color={theme.textTertiary} />
    </Pressable>}
    {(copyText || toggleNote) && <Text style={styles.dot}>·</Text>}
    {history
      ? <Pressable accessibilityRole="button" accessibilityLabel={history.label} accessibilityState={{ expanded: history.expanded }} hitSlop={8}
        onPress={history.toggle} style={({ pressed }) => [styles.history, pressed && styles.pressed]}>
        <Text numberOfLines={1} style={styles.meta}>{foot.worked}</Text>
        <Icon name={history.expanded ? 'up' : 'down'} size={ICON} color={theme.textTertiary} />
      </Pressable>
      : <Text numberOfLines={1} style={styles.meta}>{foot.worked}</Text>}
    {foot.finished && <><Text style={styles.dot}>·</Text><Text numberOfLines={1} style={styles.meta}>{foot.finished}</Text></>}
    <View style={styles.rule} />
  </View>;
});

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  row: { flexDirection: 'row', alignItems: 'center', gap: 10, minHeight: 28, paddingTop: 2 },
  meta: { flexShrink: 1, color: theme.textTertiary, fontSize: font.meta, fontVariant: ['tabular-nums'] },
  history: { flexDirection: 'row', flexShrink: 1, alignItems: 'center', gap: 4 },
  dot: { color: theme.textFaint, fontSize: font.meta },
  rule: { flex: 1, minWidth: 12, height: StyleSheet.hairlineWidth, backgroundColor: theme.fillHover },
  pressed: { opacity: OPACITY.pressed },
});
