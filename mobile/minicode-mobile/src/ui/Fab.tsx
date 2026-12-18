import { Pressable, StyleSheet, View } from 'react-native';
import { useSafeAreaInsets, type EdgeInsets } from 'react-native-safe-area-context';
import { NATIVE_SHADOW, OPACITY } from '@minicode/theme';
import { useAppearance } from '../data/appearance';
import { radius, size, space } from '../theme/type';
import { useTheme } from '../theme/ThemeProvider';
import { Frosted } from './Frosted';
import { Icon, type IconName } from './Icon';


/**
 * How far floating controls (the FAB, the composer dock, the editors' Done) sit from the screen
 * bottom: 8 pt into the safe area, which on a 34 pt one leaves 13 pt above the home indicator iOS
 * draws in its bottom 13 pt; 16 pt, the FAB's side margin, without one.
 */
export function floatBottom(insets: EdgeInsets): number {
  return insets.bottom > 0 ? insets.bottom - space.sm : space.lg;
}

/** The frosted floating action button (mockup `.fab`): bottom right, scales down when pressed. */
export function Fab({ label, onPress, icon = 'plus', disabled = false }: { label: string; onPress: () => void; icon?: IconName; disabled?: boolean }) {
  const insets = useSafeAreaInsets();
  const theme = useTheme();
  const light = useAppearance().accent === null;
  return <Pressable accessibilityRole="button" accessibilityLabel={label} accessibilityState={{ disabled }} disabled={disabled} onPress={onPress}
    style={({ pressed }) => [styles.fab, { bottom: floatBottom(insets), ...(disabled ? styles.disabled : null) }, pressed && styles.pressed]}>
    <Frosted tone="fab" radius={radius.lg} style={styles.face}>
      {light && <View testID="fab-light-glass" style={[StyleSheet.absoluteFill, { backgroundColor: theme.accent, opacity: LIGHT_GLASS }]} />}
      <Icon name={icon} size={size.fabIcon} color={light ? theme.onAccent : theme.text} strokeWidth={2} />
    </Frosted>
  </Pressable>;
}
const LIGHT_GLASS = 0.6;
const styles = StyleSheet.create({
  fab: { position: 'absolute', right: space.lg, zIndex: 12, width: size.fab, height: size.fab, borderRadius: radius.lg, ...NATIVE_SHADOW.float },
  face: { flex: 1, alignItems: 'center', justifyContent: 'center' },
  pressed: { transform: [{ scale: 0.95 }] },
  disabled: { opacity: OPACITY.disabled },
});
