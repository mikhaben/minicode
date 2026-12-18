import { memo } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { host } from '@minicode/host';
import { formatDayTime, projectName } from '@minicode/core';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import type { SessionReminder } from '@minicode/protocol';
import { errorMessage } from '../../app/types';
import { useClock } from '@minicode/ui-native';
import type { MachineKey } from '../../data/machines';
import { openSheet } from '../../sheets/sheetContext';
import { font, radius } from '../../theme/type';
import { useStyles, useTheme } from '../../theme/ThemeProvider';
import { Icon } from '../../ui/Icon';
import { toast } from '../../ui/Toast';
import { rowTitle } from './RowBody';
import { setReminder } from './sessionActions';


/** A reminder that fired and nobody dismissed, on the paired daemon `machine` (D20). */
export type FiredReminder = { machine: MachineKey; reminder: SessionReminder };

/** Clears the reminder only while it is still this one, so a newer reminder for the session stays (desktop `clearReminders`). */
async function clearFired({ machine, reminder }: FiredReminder): Promise<void> {
  try {
    await host.call('reminders.clear', { sessionId: reminder.sessionId, expectedDueAt: reminder.dueAt }, { env: machine });
  } catch (error) {
    toast({ text: errorMessage(error) });
  }
}

/**
 * One fired reminder at the top of Home (desktop `ReminderNotices`): the session and when it was
 * due; tapping it opens the session and clears the reminder, Snooze sets it again from the Remind
 * me presets, and × dismisses it. `onChange` reloads the machine's reminders after each.
 */
export const ReminderBanner = memo(function ReminderBanner({ fired, onOpen, onChange }: { fired: FiredReminder; onOpen: (fired: FiredReminder) => void; onChange: () => void }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const clock = useClock();
  const { reminder, machine } = fired;
  const title = rowTitle(reminder);
  const when = formatDayTime(reminder.dueAt, Date.now(), clock);
  async function open() {
    onOpen(fired);
    await clearFired(fired);
    onChange();
  }
  async function snooze() {
    const choice = await openSheet('remind', {});
    if (choice && choice !== 'clear' && await setReminder({ machine }, reminder.sessionId, choice)) onChange();
  }
  async function dismiss() {
    await clearFired(fired);
    onChange();
  }
  return <View style={styles.card}>
    <Pressable accessibilityRole="button" accessibilityLabel={`Open ${title}, reminder due ${when}`} onPress={() => { void open(); }}
      style={({ pressed }) => [styles.body, pressed && styles.pressed]}>
      <View style={styles.icon}><Icon name="clock" size={18} color={theme.needs} /></View>
      <View style={styles.text}>
        <Text numberOfLines={1} style={styles.title}>{title}</Text>
        <Text numberOfLines={1} style={styles.detail}>{projectName(reminder.cwd)} · {when}</Text>
      </View>
    </Pressable>
    <Pressable accessibilityRole="button" accessibilityLabel="Snooze reminder" hitSlop={4} onPress={() => { void snooze(); }}
      style={({ pressed }) => [styles.snooze, pressed && styles.pressed]}>
      <Text style={styles.snoozeLabel}>Snooze</Text>
    </Pressable>
    <Pressable accessibilityRole="button" accessibilityLabel="Dismiss reminder" hitSlop={8} onPress={() => { void dismiss(); }}
      style={({ pressed }) => [styles.dismiss, pressed && styles.pressed]}>
      <Icon name="cancel" size={16} color={theme.textTertiary} />
    </Pressable>
  </View>;
});

/** ConnectionBanner's neutral card, a step tighter, so several fired reminders stay compact. */
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  card: { flexDirection: 'row', alignItems: 'center', gap: 8, marginHorizontal: 8, marginBottom: 8, paddingVertical: 10, paddingLeft: 12, paddingRight: 6, borderRadius: radius.lg, borderWidth: 1, backgroundColor: theme.fillSubtle, borderColor: theme.strokeControl },
  body: { flex: 1, minWidth: 0, flexDirection: 'row', alignItems: 'center', gap: 12 },
  pressed: { opacity: OPACITY.pressed },
  icon: { width: 32, height: 32, borderRadius: radius.sm, alignItems: 'center', justifyContent: 'center', backgroundColor: theme.fillControl },
  text: { flex: 1, minWidth: 0, gap: 2 },
  title: { color: theme.text, fontSize: font.cardHeader, fontWeight: '600' },
  detail: { color: theme.textSecondary, fontSize: font.meta },
  snooze: { paddingVertical: 8, paddingHorizontal: 10, borderRadius: radius.sm, backgroundColor: theme.fillControl },
  snoozeLabel: { color: theme.text, fontSize: font.settingsValue, fontWeight: '600' },
  dismiss: { width: 32, height: 32, alignItems: 'center', justifyContent: 'center' },
});
