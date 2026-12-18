import { memo, type ReactNode } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import { font, size } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Icon, type IconName } from './Icon';


/**
 * A grouped-list row (mockup `.grow-row`): optional icon, title and subtitle, then a value, a
 * check or a chevron. Without `onPress` it is static text. `wrap` lets a long subtitle, such as a path,
 * run onto more lines instead of cutting it off; `footer` sits under the subtitle, such as a row of badges.
 * `titleLead` sits before the title, such as a status dot, whose word goes in `accessibilityValue`.
 * A long value, such as an address or a device name, ends in an ellipsis at 60% of the row, so the
 * title beside it keeps the rest.
 */
export const Row = memo(function Row({ title, titleLead, subtitle, footer, icon, lead, value, trailing, chevron = false, checked, danger = false, disabled = false, onPress, onLongPress, accessibilityLabel, accessibilityValue, wrap = false }: {
  title: string; titleLead?: ReactNode; subtitle?: string; footer?: ReactNode; icon?: IconName; lead?: ReactNode; value?: string; trailing?: ReactNode; chevron?: boolean;
  checked?: boolean; danger?: boolean; disabled?: boolean; onPress?: () => void; onLongPress?: () => void; accessibilityLabel?: string; accessibilityValue?: string; wrap?: boolean;
}) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const body = <>
    {(icon || lead) && <View style={styles.icon}>{lead ?? <Icon name={icon!} size={size.rowIcon} color={danger ? theme.failed : theme.textTertiary} />}</View>}
    <View style={styles.middle}>
      {titleLead
        ? <View style={styles.titleLine}>{titleLead}<Text numberOfLines={1} style={[styles.title, styles.shrink, danger && styles.danger]}>{title}</Text></View>
        : <Text numberOfLines={1} style={[styles.title, danger && styles.danger]}>{title}</Text>}
      {subtitle ? <Text numberOfLines={wrap ? undefined : 1} style={styles.subtitle}>{subtitle}</Text> : null}
      {footer}
    </View>
    {value ? <Text numberOfLines={1} style={styles.value}>{value}</Text> : null}
    {trailing}
    {checked && <Icon name="tick" size={18} color={theme.text} strokeWidth={2.25} />}
    {chevron && <Icon name="right" size={14} color={theme.textFaint} />}
  </>;
  const spokenValue = accessibilityValue === undefined ? undefined : { text: accessibilityValue };
  if (!onPress) return <View accessible accessibilityLabel={accessibilityLabel} accessibilityValue={spokenValue} style={styles.row}>{body}</View>;
  return <Pressable accessibilityRole={checked === undefined ? 'button' : 'radio'} accessibilityLabel={accessibilityLabel ?? title} accessibilityValue={spokenValue}
    accessibilityState={{ disabled, ...(checked === undefined ? {} : { checked }) }} disabled={disabled} onPress={onPress} onLongPress={onLongPress}
    style={({ pressed }) => [styles.row, pressed && styles.pressed, disabled && styles.disabled]}>{body}</Pressable>;
});
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  row: { flexDirection: 'row', alignItems: 'center', gap: 12, minHeight: size.groupRow, paddingVertical: 10, paddingHorizontal: 14 },
  pressed: { backgroundColor: theme.fillSubtle },
  disabled: { opacity: OPACITY.disabled },
  icon: { width: 22, height: 22, alignItems: 'center', justifyContent: 'center' },
  middle: { flex: 1, minWidth: 0, gap: 2 },
  titleLine: { flexDirection: 'row', alignItems: 'center', gap: 7 },
  title: { color: theme.text, fontSize: font.body, fontWeight: '500' },
  shrink: { flexShrink: 1 },
  danger: { color: theme.failed },
  subtitle: { color: theme.textTertiary, fontSize: font.meta },
  value: { flexShrink: 1, maxWidth: '60%', color: theme.textTertiary, fontSize: font.meta },
});
