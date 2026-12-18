import { memo, useEffect, useState, useSyncExternalStore } from 'react';
import { StyleSheet, Text, View, type StyleProp, type TextStyle } from 'react-native';
import Animated, { Easing, withTiming } from 'react-native-reanimated';
import { StatusTicker, WORK_TICK_MS, type WorkStatus } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import { useMotionPlays } from '../motion/MotionProvider';
import { WaveText } from '../motion/WaveText';
import { motion } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';


/** The ticker's line height: monocode's work line, 14 pt text in a 24 pt line. */
export const TICKER_LINE = 24;
const TICK = { duration: WORK_TICK_MS, easing: Easing.bezier(motion.ease[0], motion.ease[1], motion.ease[2], motion.ease[3]) };

/** The new status rises from below the line into place. */
function tickIn() {
  'worklet';
  return { initialValues: { transform: [{ translateY: TICKER_LINE }] }, animations: { transform: [{ translateY: withTiming(0, TICK) }] } };
}
/** The status it replaces rises out of the line. */
function tickOut() {
  'worklet';
  return { initialValues: { transform: [{ translateY: 0 }] }, animations: { transform: [{ translateY: withTiming(-TICKER_LINE, TICK) }] } };
}

/**
 * One clipped line of work status (monocode `MonoWorkTicker`): a new status pushes the shown one
 * up over `WORK_TICK_MS`, after the hold that core's `StatusTicker` keeps, and a live one waves
 * until the user has to act. Without motion a new status swaps in place. The caller draws what
 * leads the line, such as the harness logo and the model; `stillColor` colors each status that
 * does not wave, such as an agent's red waiting words.
 */
export const WorkTicker = memo(function WorkTicker({ status, style, stillColor }: { status: WorkStatus; style: StyleProp<TextStyle>; stillColor?: (shown: WorkStatus) => string }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const plays = useMotionPlays();
  const [ticker] = useState(() => new StatusTicker(status));
  const frame = useSyncExternalStore(ticker.subscribe, ticker.read);
  const { key, label, live, wave } = status;
  useEffect(() => { ticker.push({ key, label, live, wave }, !plays); }, [ticker, key, label, live, wave, plays]);
  useEffect(() => () => ticker.stop(), [ticker]);
  const line = (shown: WorkStatus) => shown.wave
    ? <WaveText text={shown.label} style={style} color={theme.text} restColor={theme.textTertiary} />
    : <Text numberOfLines={1} style={[style, styles.still, stillColor && { color: stillColor(shown) }]}>{shown.label}</Text>;
  return <View style={styles.ticker}>
    {frame.previous && <Animated.View key={`out:${frame.sequence}`} entering={plays ? tickOut : undefined} style={styles.previous}>{line(frame.previous)}</Animated.View>}
    <Animated.View key={frame.sequence} entering={plays && frame.previous ? tickIn : undefined}>{line(frame.current)}</Animated.View>
  </View>;
});
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  ticker: { flexShrink: 1, minWidth: 0, height: TICKER_LINE, overflow: 'hidden' },
  previous: { position: 'absolute', top: 0, left: 0 },
  still: { color: theme.textTertiary },
});
