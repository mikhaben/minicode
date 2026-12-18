import { useEffect, useState, useSyncExternalStore, type ReactNode } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import Animated, { cancelAnimation, Easing, useAnimatedStyle, useSharedValue, withRepeat, withTiming } from 'react-native-reanimated';
import MaskedView from '@react-native-masked-view/masked-view';
import { LinearGradient } from 'expo-linear-gradient';
import { StatusTicker, WORK_TICK_MS, WORK_WAVE_MS, WORK_WAVE_SPREAD, type WorkStatus } from '@minicode/core';
import type { AgentStatusView } from '@minicode/minibot';
import { Icon } from './Icon';
import { LiveDots } from './LiveDots';
import { useReducedMotion } from './useReducedMotion';
import { colors, themed } from '../theme/tokens';
import { type } from '../theme/type';

function Words({ work, color, reduced }: { work: WorkStatus; color: string; reduced: boolean }) {
  const progress = useSharedValue(0), width = useSharedValue(0);
  const spread = WORK_WAVE_SPREAD * Array.from(work.label).length;
  useEffect(() => {
    progress.value = work.wave && !reduced ? withRepeat(withTiming(1, { duration: WORK_WAVE_MS, easing: Easing.linear }), -1) : 0;
    return () => cancelAnimation(progress);
  }, [progress, work.wave, reduced]);
  const band = useAnimatedStyle(() => ({ transform: [{ translateX: width.value * (1.5 * progress.value - 0.25) - spread }] }));
  const text = <Text numberOfLines={1} style={[styles.words, { color: work.wave && !reduced ? colors.ink : color }, work.wave && !reduced && styles.dim]} onLayout={event => { width.value = event.nativeEvent.layout.width; }}>{work.label}</Text>;
  return <View style={styles.wordBox}>{text}{work.wave && !reduced && <MaskedView pointerEvents="none" accessibilityElementsHidden importantForAccessibility="no-hide-descendants" style={StyleSheet.absoluteFill}
    maskElement={<Animated.View style={[styles.band, { width: 2 * spread }, band]}><LinearGradient colors={['transparent', 'black', 'transparent']} start={{ x: 0, y: 0.5 }} end={{ x: 1, y: 0.5 }} style={StyleSheet.absoluteFill} /></Animated.View>}>
    <Text numberOfLines={1} style={[styles.words, { color: colors.ink }]}>{work.label}</Text>
  </MaskedView>}</View>;
}

const TICK = { duration: WORK_TICK_MS, easing: Easing.bezier(0.2, 0, 0, 1) };
function tickIn() { 'worklet'; return { initialValues: { transform: [{ translateY: 24 }] }, animations: { transform: [{ translateY: withTiming(0, TICK) }] } }; }
function tickOut() { 'worklet'; return { initialValues: { transform: [{ translateY: 0 }] }, animations: { transform: [{ translateY: withTiming(-24, TICK) }] } }; }

export function AgentStatus({ view, size, action, settled = false, scope }: {
  view: AgentStatusView; size: 'line' | 'mark'; action?: ReactNode; settled?: boolean; scope?: object;
}) {
  const reduced = useReducedMotion(), still = reduced || settled || size === 'mark';
  const { key, label, live, wave } = view.work;
  const [owner, setOwner] = useState(() => ({ scope, ticker: new StatusTicker(view.work) }));
  let ticker = owner.ticker;
  if (owner.scope !== scope) {
    ticker = new StatusTicker(view.work);
    setOwner({ scope, ticker });
  }
  const frame = useSyncExternalStore(ticker.subscribe, ticker.read);
  useEffect(() => { ticker.push({ key, label, live: settled ? false : live, wave: settled ? false : wave }, still); }, [ticker, key, label, live, wave, still, settled]);
  useEffect(() => () => ticker.stop(), [ticker]);
  const color = view.tone === 'need' || view.tone === 'failed' ? colors.attn : view.tone === 'done' || view.tone === 'stopped' ? colors.ink3 : colors.ink2;
  const words = `${view.work.label}${view.tag ? ` · ${view.tag}` : ''}`;
  const mark = view.tone === 'done' ? <Icon name="check" size={14} color={colors.ok} />
    : view.tone === 'need' ? <Icon name="circle" size={8} color={colors.attn} fill={colors.attn} />
    : view.tone === 'failed' ? <Icon name="x" size={14} color={colors.attn} />
    : view.tone === 'stopped' ? <Icon name="square" size={12} color={colors.ink3} fill={colors.ink3} />
    : view.tone === 'run' || view.tone === 'background' ? settled || (!view.work.live && view.kind !== 'sending') ? <Icon name="circle" size={8} color={color} /> : <LiveDots color={view.tone === 'run' ? colors.accent : colors.ink3} />
    : <Icon name="circle" size={8} color={colors.ink3} />;
  if (size === 'mark') return <View accessible accessibilityLabel={words} style={styles.mark}>{mark}</View>;
  return <View style={styles.line}>
    <View accessible accessibilityRole="text" accessibilityLiveRegion="polite" accessibilityLabel={words} style={styles.signature}>
      {view.tone === 'done' && mark}
      <View style={styles.ticker}>
        {frame.previous && !still && <Animated.View key={`out:${frame.sequence}`} entering={tickOut} style={styles.previous}><Words work={frame.previous} color={color} reduced={still} /></Animated.View>}
        <Animated.View key={frame.sequence} entering={!still && frame.previous ? tickIn : undefined}><Words work={frame.current} color={color} reduced={still} /></Animated.View>
      </View>
      {view.tag && <Text numberOfLines={1} style={[styles.words, { color }]}>· {view.tag}</Text>}
    </View>{action}
  </View>;
}

// Round-10 A .al/.as: 13.5pt words and an 8pt gap.
const styles = themed(() => StyleSheet.create({
  line: { flexDirection: 'row', alignItems: 'center', gap: 8, minWidth: 0, maxWidth: '100%', flexShrink: 1 },
  signature: { flexDirection: 'row', alignItems: 'center', gap: 6, minWidth: 0, maxWidth: '100%', flexShrink: 1 },
  ticker: { minWidth: 0, flexShrink: 1, minHeight: 24, overflow: 'hidden', justifyContent: 'center' },
  previous: { position: 'absolute', top: 0, left: 0 },
  wordBox: { minWidth: 0 }, words: { ...type.meta, fontSize: 13.5, lineHeight: 24 },
  mark: { width: 14, height: 14, alignItems: 'center', justifyContent: 'center' },
  // Minicode WaveText's full-color band over its 40% base.
  dim: { opacity: 0.4 }, band: { position: 'absolute', top: 0, bottom: 0, left: 0 },
}));
