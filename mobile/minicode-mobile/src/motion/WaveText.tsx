import { memo } from 'react';
import { StyleSheet, Text, View, type StyleProp, type TextStyle } from 'react-native';
import MaskedView from '@react-native-masked-view/masked-view';
import { LinearGradient } from 'expo-linear-gradient';
import Animated, { useAnimatedStyle, useSharedValue, type SharedValue } from 'react-native-reanimated';
import { WORK_WAVE_MS, WORK_WAVE_SPREAD } from '@minicode/core';
import { useMotion } from './MotionProvider';


/** The label's strength outside the band (monocode `.shimmer-text`: the content color at 0.4). */
const DIM = 0.4;
/** The band as a mask: only alpha counts, rising linearly to full at its centre and back. */
const BAND = ['transparent', 'black', 'transparent'] as const;

/**
 * A label a band of full colour sweeps across, the desktop's `.shimmer-text`: the text sits at 40%
 * of `color` and the band, `WORK_WAVE_SPREAD` pt per character either side of its centre, crosses
 * from a quarter of the width before the label to a quarter after it every `WORK_WAVE_MS`,
 * linearly. Without motion it is plain text in `restColor`.
 */
export const WaveText = memo(function WaveText({ text, style, color, restColor }: {
  text: string; style: StyleProp<TextStyle>; color: string; restColor: string;
}) {
  const { time, active } = useMotion();
  if (!active) return <Text numberOfLines={1} style={[style, { color: restColor }]}>{text}</Text>;
  return <Wave text={text} style={style} color={color} time={time} />;
});

/**
 * The dim label is the one laid out and read by VoiceOver; the label in full `color` lies over
 * it, masked by the band, so the line has one animated view however long it is (D108): the
 * band's translation, read from the shared clock (D50).
 */
function Wave({ text, style, color, time }: { text: string; style: StyleProp<TextStyle>; color: string; time: SharedValue<number> }) {
  const width = useSharedValue(0);
  const spread = WORK_WAVE_SPREAD * Array.from(text).length;
  const band = useAnimatedStyle(() => {
    const span = width.value;
    // Until the label is measured the band waits just off its left edge.
    const centre = span > 0 ? span * (1.5 * ((time.value % WORK_WAVE_MS) / WORK_WAVE_MS) - 0.25) : -spread;
    return { transform: [{ translateX: centre - spread }] };
  }, [spread]);
  return <View>
    <Text numberOfLines={1} style={[style, { color }, styles.dim]} onLayout={event => { width.value = event.nativeEvent.layout.width; }}>{text}</Text>
    <MaskedView testID="wave" pointerEvents="none" accessibilityElementsHidden importantForAccessibility="no-hide-descendants" style={StyleSheet.absoluteFill}
      maskElement={<Animated.View testID="wave-band" style={[styles.band, { width: 2 * spread }, band]}>
        <LinearGradient colors={BAND} start={{ x: 0, y: 0.5 }} end={{ x: 1, y: 0.5 }} style={StyleSheet.absoluteFill} />
      </Animated.View>}>
      <Text numberOfLines={1} style={[style, { color }]}>{text}</Text>
    </MaskedView>
  </View>;
}

const styles = StyleSheet.create({
  dim: { opacity: DIM },
  band: { position: 'absolute', top: 0, bottom: 0, left: 0 },
});
