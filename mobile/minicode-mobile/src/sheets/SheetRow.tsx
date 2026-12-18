import { memo, type ReactNode } from 'react';
import { Pressable, StyleSheet, Text, View, type AccessibilityActionInfo } from 'react-native';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import { font, fontFamily, radius, size } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Icon } from '../ui/Icon';


/**
 * A picker row (mockup `.prow`, app.js:581): lead, title and subtitle, a tail, and a check when
 * chosen. A menu row is a button rather than a choice; a danger row is red (the session menu's Delete);
 * a mono row names a command (the commands sheet). `action` is what a button in the tail does, for
 * VoiceOver, which reads the row as one element.
 */
export const SheetRow = memo(function SheetRow({ title, subtitle, lead, tail, on = false, disabled = false, role = 'radio', danger = false, mono = false, onPress, accessibilityLabel, action }: {
  title: string; subtitle?: string; lead?: ReactNode; tail?: ReactNode; on?: boolean; disabled?: boolean; role?: 'radio' | 'button'; danger?: boolean; mono?: boolean; onPress: () => void; accessibilityLabel?: string;
  action?: { label: string; run: () => void };
}) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  return <Pressable accessibilityRole={role} accessibilityLabel={accessibilityLabel ?? title} accessibilityState={role === 'radio' ? { checked: on, disabled } : { disabled }} disabled={disabled} onPress={onPress}
    {...(action ? { accessibilityActions: [{ name: 'action', label: action.label }] satisfies AccessibilityActionInfo[], onAccessibilityAction: action.run } : {})}
    style={({ pressed }) => [styles.row, on ? styles.on : pressed && styles.pressed, disabled && styles.disabled]}>
    {lead ? <View testID="sheet-row-lead" style={styles.lead}>{lead}</View> : null}
    <View style={styles.middle}>
      <Text numberOfLines={1} style={[styles.title, danger && styles.danger, mono && styles.mono]}>{title}</Text>
      {subtitle ? <Text numberOfLines={1} style={styles.subtitle}>{subtitle}</Text> : null}
    </View>
    {tail}
    {on && <Icon name="tick" size={18} color={theme.text} strokeWidth={2.25} />}
  </Pressable>;
});
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  row: { flexDirection: 'row', alignItems: 'center', gap: 14, minHeight: size.sheetRow, paddingVertical: 6, paddingHorizontal: 10, borderRadius: radius.md },
  on: { backgroundColor: theme.fillSelected },
  pressed: { backgroundColor: theme.fillSubtle },
  disabled: { opacity: OPACITY.disabled },
  lead: { width: 24, height: 24, alignItems: 'center', justifyContent: 'center' },
  middle: { flex: 1, minWidth: 0, gap: 1 },
  title: { color: theme.text, fontSize: font.rowTitleSmall, fontWeight: '600' },
  danger: { color: theme.failed },
  mono: { fontFamily: fontFamily.mono, fontSize: 14.5 },
  subtitle: { color: theme.textTertiary, fontSize: font.meta },
});
