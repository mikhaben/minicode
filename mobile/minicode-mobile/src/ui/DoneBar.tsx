import { Pressable, StyleSheet, Text, View } from 'react-native';
import { useKeyboardState } from 'react-native-keyboard-controller';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { NATIVE_SHADOW, OPACITY, type ThemeTokens } from '@minicode/theme';
import { font, radius } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';
import { BlurBand } from './BlurBand';
import { floatBottom } from './Fab';


const DONE_HEIGHT = 50;

/** The floating Done button and its gap above the screen bottom, where the FAB and the composer float (`floatBottom`). */
export function useDoneBarHeight(): number {
  return floatBottom(useSafeAreaInsets()) + DONE_HEIGHT;
}

/** Saves an editor while the keyboard is down; its native accessory owns Done while typing. */
export function DoneBar({ onPress, disabled = false }: { onPress: () => void; disabled?: boolean }) {
  const styles = useStyles(makeStyles);
  const insets = useSafeAreaInsets();
  const keyboardVisible = useKeyboardState(state => state.isVisible);
  const height = useDoneBarHeight() + 10;
  if (keyboardVisible) return null;
  return <View testID="done-bar-dock" pointerEvents="box-none" style={[styles.dock, { height }]}>
    <BlurBand position="bottom" height={height}>
      <View testID="done-bar-actions" style={[styles.floatbar, { bottom: floatBottom(insets) }]}>
        <Pressable accessibilityRole="button" accessibilityLabel="Done" accessibilityState={{ disabled }} disabled={disabled} onPress={onPress}
          style={({ pressed }) => [styles.done, disabled && styles.disabled, pressed && styles.pressed]}>
          <Text style={styles.doneText}>Done</Text>
        </Pressable>
      </View>
    </BlurBand>
  </View>;
}
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  dock: { position: 'absolute', bottom: 0, left: 0, right: 0, zIndex: 8 },
  floatbar: { position: 'absolute', left: 16, right: 16, flexDirection: 'row' },
  done: { flex: 1, height: DONE_HEIGHT, borderRadius: radius.md, alignItems: 'center', justifyContent: 'center', backgroundColor: theme.accent, ...NATIVE_SHADOW.float },
  doneText: { color: theme.onAccent, fontSize: font.button, fontWeight: '600' },
  disabled: { opacity: OPACITY.disabled },
  pressed: { opacity: OPACITY.pressed },
});
