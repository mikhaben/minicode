import { type Ref } from 'react';
import { ActivityIndicator, Pressable, StyleSheet, Text, type View } from 'react-native';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import { font, radius, size } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Icon, type IconName } from './Icon';


export type ButtonVariant = 'primary' | 'secondary' | 'danger';

/**
 * The mockup's `.btn`: 44 pt (32 pt small), a filled primary, secondary or danger face. While
 * `loading`, the work it started runs: a spinner takes the label's place and taps do nothing.
 */
export function Button({ label, onPress, variant = 'secondary', small = false, icon, disabled = false, loading = false, ref }: {
  label: string; onPress: () => void; variant?: ButtonVariant; small?: boolean; icon?: IconName; disabled?: boolean; loading?: boolean; ref?: Ref<View>;
}) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const foreground = variant === 'primary' ? theme.onAccent : variant === 'danger' ? theme.failed : theme.text;
  return <Pressable ref={ref} accessibilityRole="button" accessibilityLabel={label} accessibilityState={{ disabled: disabled || loading, busy: loading }} disabled={disabled || loading} onPress={onPress}
    style={({ pressed }) => [styles.button, small && styles.small, styles[variant], disabled ? styles.disabled : pressed && styles.pressed]}>
    {loading ? <ActivityIndicator color={foreground} /> : <>
      {icon && <Icon name={icon} size={17} color={foreground} />}
      <Text numberOfLines={1} style={[styles.label, small && styles.smallLabel, { color: foreground }]}>{label}</Text>
    </>}
  </Pressable>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  button: { minHeight: size.button, borderRadius: radius.md, paddingHorizontal: 16, flexDirection: 'row', alignItems: 'center', justifyContent: 'center', gap: 8 },
  small: { minHeight: size.buttonSmall, borderRadius: radius.sm, paddingHorizontal: 12 },
  primary: { backgroundColor: theme.accent },
  secondary: { backgroundColor: theme.fillControl },
  danger: { backgroundColor: theme.failedSoft },
  label: { fontSize: font.button, fontWeight: '600' },
  smallLabel: { fontSize: font.buttonSmall },
  disabled: { opacity: OPACITY.disabled },
  pressed: { opacity: OPACITY.pressed },
});
