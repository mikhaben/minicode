import type { ReactNode } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import { font, radius } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';


export function SignatureLine({ icon, name, status, wrap = false, onPress, label, value, expanded }: {
  icon: ReactNode; name?: string; status?: ReactNode; wrap?: boolean; onPress?: () => void; label?: string; value?: string; expanded?: boolean;
}) {
  const styles = useStyles(makeStyles);
  const accessibilityValue = value ? { text: value } : undefined;
  const body = <>
    <View testID="signature-pill" style={[styles.pill, !!status && !wrap && styles.besideStatus]}>
      {icon}
      {name && <Text numberOfLines={1} style={styles.name}>{name}</Text>}
    </View>
    {status && <View style={styles.status}>{status}</View>}
  </>;
  return onPress
    ? <Pressable accessibilityRole="button" accessibilityLabel={label ?? name} accessibilityValue={accessibilityValue} accessibilityState={expanded === undefined ? undefined : { expanded }} onPress={onPress} hitSlop={8}
      style={({ pressed }) => [styles.row, wrap && styles.wrap, pressed && styles.pressed]}>{body}</Pressable>
    : <View accessibilityLabel={label} accessibilityValue={accessibilityValue} style={[styles.row, wrap && styles.wrap]}>{body}</View>;
}

// Approved mobile feed: .pill is 28 pt, with 9/12 pt insets and a 6 pt icon gap.
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  row: { flexDirection: 'row', alignItems: 'center', columnGap: 8, rowGap: 2, minHeight: 28, maxWidth: '100%' },
  wrap: { flexWrap: 'wrap' },
  pill: { flexDirection: 'row', alignItems: 'center', gap: 6, maxWidth: '100%', flexShrink: 1, minHeight: 28, paddingLeft: 9, paddingRight: 12, borderRadius: radius.md, backgroundColor: theme.fillHover },
  name: { flexShrink: 1, color: theme.textSecondary, fontSize: font.bodySmall, fontWeight: '500' },
  // The mobile feed's model pill leaves at least 40% of the line for its status (.tl .pill).
  besideStatus: { maxWidth: '60%' },
  status: { flexDirection: 'row', alignItems: 'center', gap: 6, minWidth: 0, maxWidth: '100%', flexShrink: 1 },
  pressed: { opacity: OPACITY.pressed },
});
