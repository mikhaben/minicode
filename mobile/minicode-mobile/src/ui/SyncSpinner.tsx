import { ActivityIndicator, StyleSheet, View } from 'react-native';
import { useMotionPlays } from '../motion/MotionProvider';

const ACTIVITY_INDICATOR_SMALL = 20;

export function SyncSpinner({ size, color, testID = 'scope-sync-spinner' }: { size: number; color: string; testID?: string }) {
  const plays = useMotionPlays();
  return <View testID={testID} accessible accessibilityLabel="Updating" pointerEvents="none" style={[styles.box, { width: size, height: size }]}>
    <ActivityIndicator
      size="small"
      color={color}
      animating={plays}
      hidesWhenStopped={false}
      style={{ transform: [{ scale: size / ACTIVITY_INDICATOR_SMALL }] }}
    />
  </View>;
}

const styles = StyleSheet.create({
  box: { alignItems: 'center', justifyContent: 'center' },
});
