import type { ReactNode } from 'react';
import { Pressable, StyleSheet, View } from 'react-native';
import { KeyboardStickyView } from 'react-native-keyboard-controller';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { FloatSurface } from '../ui/FloatSurface';
import { Icon } from '../ui/Icon';
import { themed } from '../theme/tokens';

/** The composer floating right above the bottom inset, with Jump to latest above it once the thread is scrolled away from its end. */
export function DockSurface({ children, showJump, onJump, onHeight }: { children: ReactNode; showJump: boolean; onJump(): void; onHeight(height: number): void }) {
  const inset = useSafeAreaInsets();
  return <KeyboardStickyView style={[styles.dock, { bottom: Math.max(28, inset.bottom) }]} offset={{ closed: 0, opened: Math.max(28, inset.bottom) - 8 }}>
    {showJump && <View style={styles.jump}><Pressable accessibilityRole="button" accessibilityLabel="Jump to latest" onPress={onJump}><FloatSurface radius={20} style={styles.jumpFace}><Icon name="arrow-down" size={18} /></FloatSurface></Pressable></View>}
    <View testID="composer-dock" onLayout={event => onHeight(event.nativeEvent.layout.height)}>{children}</View>
  </KeyboardStickyView>;
}
const styles = themed(() => StyleSheet.create({
  dock: { position: 'absolute', left: 10, right: 10 },
  jump: { alignItems: 'flex-end', paddingRight: 10, paddingBottom: 10 }, jumpFace: { width: 40, height: 40, alignItems: 'center', justifyContent: 'center' },
}));
