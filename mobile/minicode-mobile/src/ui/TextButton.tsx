import { Pressable, StyleSheet, Text } from 'react-native';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import { font, radius } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';


/** A borderless text action (mockup `.txt`): header Done or Delete, banner and toast actions; `quiet` for a secondary choice beside a button (D84). */
export function TextButton({ label, onPress, tone = 'default', disabled = false }: { label: string; onPress: () => void; tone?: 'default' | 'danger' | 'accent' | 'quiet'; disabled?: boolean }) {
  const styles = useStyles(makeStyles);
  return <Pressable accessibilityRole="button" accessibilityLabel={label} accessibilityState={{ disabled }} disabled={disabled} hitSlop={4} onPress={onPress}
    style={({ pressed }) => [styles.button, pressed && styles.pressed, disabled && styles.disabled]}>
    <Text style={[styles.label, styles[tone]]}>{label}</Text>
  </Pressable>;
}
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  button: { paddingVertical: 8, paddingHorizontal: 10, borderRadius: radius.sm },
  pressed: { backgroundColor: theme.fillHover },
  disabled: { opacity: OPACITY.disabled },
  label: { fontSize: font.body, fontWeight: '600' },
  default: { color: theme.text },
  danger: { color: theme.failed },
  accent: { color: theme.accent },
  quiet: { color: theme.textTertiary },
});
