import { StyleSheet, Text, View } from 'react-native';
import Svg, { Circle, Line, Path } from 'react-native-svg';
import { meterState, NO_DATA, sparkPoints, statMeaning, trendArrow, visualHue, withAlpha } from '@minicode/core';
import type { CalloutBlock, MetersBlock, StatsBlock } from '@minicode/protocol';
import { BODY_PAD_X, Empty, Frame } from './Frame';
import type { VisualInk } from './look';

const STATS_COLUMNS = 4;
export const STAT_TILE_MIN = 150;
const SPARK_WIDTH = 64;
const SPARK_HEIGHT = 22;
const EMPTY_HEIGHT = 84;
const TRACK = 6;
const TRACK_RADIUS = 3;
const MARK = 2;
const MARK_OVERHANG = 3;
const TINT = 0.14;
const ICON = 16;

export function statColumns(width: number, tiles: number): number {
  return Math.max(1, Math.min(STATS_COLUMNS, tiles, Math.floor(width / STAT_TILE_MIN)));
}

function Spark({ values, line, end }: { values: readonly number[]; line: string; end: string }) {
  const points = sparkPoints(values, SPARK_WIDTH, SPARK_HEIGHT);
  if (points.length < 2) return null;
  const tip = points[points.length - 1];
  return <Svg width={SPARK_WIDTH} height={SPARK_HEIGHT} style={styles.spark}>
    <Path d={points.map((point, index) => `${index ? 'L' : 'M'}${point.x} ${point.y}`).join('')} stroke={line} strokeWidth={1.5} strokeLinejoin="round" strokeLinecap="round" fill="none" />
    <Circle cx={tip.x} cy={tip.y} r={2.5} fill={end} />
  </Svg>;
}

export function Stats({ stats, width, ink }: { stats: StatsBlock; width: number; ink: VisualInk }) {
  if (stats.tiles.length === 0) return <Frame ink={ink}><Empty text={NO_DATA} height={EMPTY_HEIGHT} ink={ink} /></Frame>;
  const columns = statColumns(width, stats.tiles.length);
  return <Frame ink={ink}>
    <View style={styles.tiles}>
      {stats.tiles.map((tile, index) => {
        const meaning = statMeaning(tile);
        const hue = visualHue(tile.color);
        const sparkValues = (tile.spark ?? []).filter(Number.isFinite);
        const hasSpark = sparkValues.length >= 2;
        return <View key={index} testID="visual-stat" style={[styles.tile, { width: `${100 / columns}%`, borderColor: ink.frameRing }, index % columns > 0 && styles.left, index >= columns && styles.top]}>
          <View style={styles.tileHead}>
            <Text numberOfLines={1} style={[ink.fonts.regular, styles.label, { color: ink.muted }]}>{tile.label}</Text>
            {hasSpark && <Spark values={sparkValues} line={ink.spark} end={ink.hue(visualHue(tile.sparkColor) ?? 'accent')} />}
          </View>
          <Text numberOfLines={1} style={[ink.fonts.semibold, styles.value, { color: hue ? ink.hue(hue) : ink.text }]}>{tile.value}</Text>
          {!!tile.delta && <Text numberOfLines={1} style={[ink.fonts.regular, styles.delta, { color: meaning === 'good' ? ink.good : meaning === 'bad' ? ink.bad : ink.muted }]}>{trendArrow(tile.trend)}{tile.delta}</Text>}
        </View>;
      })}
    </View>
  </Frame>;
}

export function Meters({ meters, title, ink }: { meters: MetersBlock; title?: string | null; ink: VisualInk }) {
  return <Frame title={title} ink={ink}>
    {meters.meters.length === 0
      ? <Empty text={NO_DATA} height={EMPTY_HEIGHT} ink={ink} />
      : <View style={[styles.meters, { paddingTop: title ? 6 : 14 }]}>
        {meters.meters.map((meter, index) => {
          const state = meterState(meter);
          const fill = state.fill === 'bad' ? ink.bad : state.fill === 'warn' ? ink.warn : ink.hue(state.fill);
          return <View key={index} testID="visual-meter" style={styles.meter}>
            <View style={styles.meterHead}>
              <Text numberOfLines={1} style={[ink.fonts.regular, styles.meterLabel, { color: ink.text }]}>{meter.label}</Text>
              <Text numberOfLines={1} style={[ink.fonts.regular, styles.reading, { color: ink.muted }]}>{state.reading}</Text>
            </View>
            <View style={[styles.track, { backgroundColor: state.tinted ? withAlpha(fill, TINT) : ink.track }]}>
              <View testID="visual-meter-fill" style={[styles.fill, { width: `${state.fraction * 100}%`, backgroundColor: fill }]} />
              {state.mark !== undefined && <View style={[styles.mark, { left: `${state.mark * 100}%`, backgroundColor: ink.ground }]} />}
            </View>
          </View>;
        })}
      </View>}
  </Frame>;
}

function CalloutIcon({ tone, color }: { tone: CalloutBlock['tone']; color: string }) {
  return <Svg width={ICON} height={ICON} viewBox="0 0 24 24">
    {tone === 'warning'
      ? <Path d="M12 3.5 2.5 20h19L12 3.5Z" stroke={color} strokeWidth={1.8} strokeLinejoin="round" fill="none" />
      : <Circle cx={12} cy={12} r={9} stroke={color} strokeWidth={1.8} fill="none" />}
    {tone === 'warning' || tone === 'error'
      ? <><Line x1={12} y1={tone === 'warning' ? 10 : 7.5} x2={12} y2={tone === 'warning' ? 14 : 12.5} stroke={color} strokeWidth={1.8} strokeLinecap="round" /><Circle cx={12} cy={tone === 'warning' ? 17 : 16} r={1.1} fill={color} /></>
      : <><Line x1={12} y1={11} x2={12} y2={16.5} stroke={color} strokeWidth={1.8} strokeLinecap="round" /><Circle cx={12} cy={7.8} r={1.1} fill={color} /></>}
  </Svg>;
}

export function Callout({ callout, ink }: { callout: CalloutBlock; ink: VisualInk }) {
  const [icon, fill, ring] = callout.tone === 'warning' ? [ink.warn, ink.warnTint, ink.warnLine]
    : callout.tone === 'error' ? [ink.bad, ink.badTint, ink.badLine]
    : [ink.muted, ink.frame, ink.frameRing];
  return <View testID="visual-callout" style={[styles.callout, { borderRadius: ink.radius, backgroundColor: fill, borderColor: ring }]}>
    <CalloutIcon tone={callout.tone} color={icon} />
    <Text style={[ink.fonts.regular, styles.calloutText, { color: ink.text }]}>{callout.text}</Text>
  </View>;
}

const styles = StyleSheet.create({
  tiles: { flexDirection: 'row', flexWrap: 'wrap' },
  tile: { minWidth: 0, paddingHorizontal: 14, paddingVertical: 13, gap: 2 },
  left: { borderLeftWidth: 1 },
  top: { borderTopWidth: 1 },
  tileHead: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', gap: 8 },
  label: { flex: 1, minWidth: 0, fontSize: 12.5 },
  value: { fontSize: 24, lineHeight: 29, fontVariant: ['tabular-nums'] },
  delta: { fontSize: 12 },
  spark: { flexShrink: 0 },
  meters: { paddingHorizontal: BODY_PAD_X, paddingBottom: 14, gap: 14 },
  meter: { gap: 7 },
  meterHead: { flexDirection: 'row', alignItems: 'baseline', justifyContent: 'space-between', gap: 12 },
  meterLabel: { flexShrink: 1, fontSize: 13 },
  reading: { flexShrink: 0, maxWidth: '55%', fontSize: 12.5, fontVariant: ['tabular-nums'] },
  track: { height: TRACK, borderRadius: TRACK_RADIUS },
  fill: { height: '100%', borderRadius: TRACK_RADIUS },
  mark: { position: 'absolute', top: -MARK_OVERHANG, bottom: -MARK_OVERHANG, width: MARK, marginLeft: -MARK / 2, borderRadius: MARK / 2 },
  callout: { minHeight: 38, paddingHorizontal: 12, paddingVertical: 8, flexDirection: 'row', alignItems: 'center', gap: 10, borderWidth: 1 },
  calloutText: { flex: 1, minWidth: 0, fontSize: 13.5, lineHeight: 19 },
});
