import { memo } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { turnFoot } from '@minicode/core';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import { useClock } from '@minicode/ui-native';
import { font } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Icon } from '../ui/Icon';
import { useChat } from './chatContext';
import { useCopy } from './copy';
import { FootOrb, type TurnOrb } from './EndOrb';
import type { AgentTurnView } from './turns';

const ICON = 15;

export const TurnFooter = memo(function TurnFooter({ turn, noteId, orb }: { turn: AgentTurnView; noteId?: string; orb?: TurnOrb }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const chat = useChat();
  const { copied, copy } = useCopy();
  const foot = turnFoot(turn, useClock());
  if (!foot) return null;
  const noteBlockId = turn.noteBlockId;
  const toggleNote = noteBlockId ? () => chat.note({ sessionId: chat.sessionId, blockId: noteBlockId, text: turn.copyText, ...(noteId ? { noteId } : {}) }) : undefined;
  return <View testID="turn-footer" style={styles.row}>
    {orb && <FootOrb turn={turn} orb={orb} />}
    {turn.copyText ? <Pressable accessibilityRole="button" accessibilityLabel={copied ? 'Copied' : 'Copy'} hitSlop={8} onPress={() => copy(turn.copyText)} style={({ pressed }) => pressed && styles.pressed}>
      <Icon name={copied ? 'tick' : 'copy'} size={ICON} color={theme.textTertiary} />
    </Pressable> : null}
    {toggleNote && <Pressable accessibilityRole="button" accessibilityLabel={noteId ? 'Remove from notes' : 'Add to notes'} hitSlop={8} onPress={toggleNote} style={({ pressed }) => pressed && styles.pressed}>
      <Icon name={noteId ? 'noteRemove' : 'note'} size={ICON} color={theme.textTertiary} />
    </Pressable>}
    {(turn.copyText || toggleNote) && <Text style={styles.dot}>·</Text>}
    <Text numberOfLines={1} style={styles.meta}>{foot.worked}</Text>
    {foot.finished && <><Text style={styles.dot}>·</Text><Text numberOfLines={1} style={styles.meta}>{foot.finished}</Text></>}
    <View style={styles.rule} />
  </View>;
});

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  row: { flexDirection: 'row', alignItems: 'center', gap: 10, minHeight: 28, paddingTop: 2 },
  meta: { flexShrink: 1, color: theme.textTertiary, fontSize: font.meta, fontVariant: ['tabular-nums'] },
  dot: { color: theme.textFaint, fontSize: font.meta },
  rule: { flex: 1, minWidth: 12, height: StyleSheet.hairlineWidth, backgroundColor: theme.fillHover },
  pressed: { opacity: OPACITY.pressed },
});
