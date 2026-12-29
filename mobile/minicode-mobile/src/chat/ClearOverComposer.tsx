import { useState } from 'react';
import { StyleSheet, type LayoutRectangle } from 'react-native';
import Animated, { useAnimatedStyle, type SharedValue } from 'react-native-reanimated';
import { space } from '../theme/type';
import { ClearInput } from '../ui/KeyboardInput';
import { clearBesideBubbles } from './agentBubbleModel';

export function ClearOverComposer({ composer, bubbleRow, onClear, onWidth }: {
  composer: SharedValue<LayoutRectangle | null>; bubbleRow: SharedValue<LayoutRectangle | null> | undefined;
  onClear: () => void; onWidth: (width: number) => void;
}) {
  const [box, setBox] = useState<LayoutRectangle>();
  const beside = useAnimatedStyle(() => {
    const at = composer.get();
    const shift = at && box ? clearBesideBubbles({ ...box, x: at.x + box.x, y: at.y + box.y }, bubbleRow?.get() ?? null) : { x: 0, y: 0 };
    return { transform: [{ translateX: shift.x }, { translateY: shift.y }] };
  });
  return <Animated.View testID="composer-clear" pointerEvents="box-none" style={[styles.clear, beside]}
    onLayout={event => { setBox(event.nativeEvent.layout); onWidth(event.nativeEvent.layout.width); }}>
    <ClearInput ordered onClear={onClear} />
  </Animated.View>;
}

const styles = StyleSheet.create({
  clear: { position: 'absolute', right: 0, bottom: '100%', marginBottom: space.sm },
});
