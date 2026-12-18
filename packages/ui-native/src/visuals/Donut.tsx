import { StyleSheet, Text, View } from 'react-native';
import Svg, { Path } from 'react-native-svg';
import { donutArcs, donutParts, NO_DATA, valueText } from '@minicode/core';
import type { ChartBlock } from '@minicode/protocol';
import { Frame, Swatch } from './Frame';
import type { VisualInk } from './look';

const SIDE = 188;
const OUTER = 84;
const INNER = 60;
const LEGEND_ROW = 30;
const GAP = 28;
const PAD_X = 18;
const LEGEND_SWATCH = 10;
const LEGEND_SWATCH_RADIUS = 3;
const SHARE_WIDTH = 44;
export const DONUT_LEGEND_MIN = 240;

export function donutBeside(width: number): boolean {
  return width - 2 * PAD_X >= SIDE + GAP + DONUT_LEGEND_MIN;
}

export function Donut({ chart, title, width, ink }: { chart: ChartBlock; title?: string | null; width: number; ink: VisualInk }) {
  const { parts, total } = donutParts(chart);
  const colors = parts.map(part => ink.hue(part.hue));
  const arcs = donutArcs(parts.map(part => part.value), SIDE / 2, OUTER, INNER);
  const empty = total <= 0;
  const beside = donutBeside(width);
  return <Frame title={title} ink={ink}>
    <View testID="visual-donut" style={[styles.body, beside ? styles.beside : styles.under]}>
      <View style={styles.picture}>
        <Svg width={SIDE} height={SIDE}>
          {empty
            ? <Path d={donutArcs([1], SIDE / 2, OUTER, INNER)[0].path} fill={ink.track} fillRule="evenodd" />
            : arcs.map(arc => <Path key={arc.index} testID="visual-donut-slice" d={arc.path} fill={colors[arc.index]} fillRule="evenodd" />)}
        </Svg>
        {!empty && <View style={styles.center}>
          <Text numberOfLines={1} style={[ink.fonts.semibold, styles.total, { color: ink.text }]}>{valueText(total, chart.unit)}</Text>
          {!!chart.series[0]?.name && <Text numberOfLines={1} style={[ink.fonts.regular, styles.series, { color: ink.muted }]}>{chart.series[0].name}</Text>}
        </View>}
      </View>
      {empty
        ? <Text style={[ink.fonts.regular, styles.part, { color: ink.muted }]}>{NO_DATA}</Text>
        : <View style={[styles.legend, beside && styles.legendBeside]}>
          {parts.map((part, index) => <View key={index} testID="visual-donut-part" style={styles.row}>
            <Swatch color={colors[index]} size={LEGEND_SWATCH} radius={LEGEND_SWATCH_RADIUS} />
            <Text numberOfLines={1} style={[ink.fonts.regular, styles.name, { color: ink.textSecondary }]}>{part.name}</Text>
            <Text numberOfLines={1} style={[ink.fonts.regular, styles.part, styles.number, styles.value, { color: ink.text }]}>{part.text}</Text>
            <Text numberOfLines={1} style={[ink.fonts.regular, styles.part, styles.number, styles.share, { color: ink.faint }]}>{part.share}</Text>
          </View>)}
        </View>}
    </View>
  </Frame>;
}

const styles = StyleSheet.create({
  body: { paddingHorizontal: PAD_X, paddingTop: 6, paddingBottom: 16, gap: GAP },
  beside: { flexDirection: 'row', alignItems: 'center' },
  under: { alignItems: 'center', gap: 16 },
  picture: { width: SIDE, height: SIDE },
  center: { position: 'absolute', top: 0, left: 0, right: 0, bottom: 0, alignItems: 'center', justifyContent: 'center' },
  total: { maxWidth: INNER * 1.7, fontSize: 20, fontVariant: ['tabular-nums'] },
  series: { maxWidth: INNER * 1.6, fontSize: 12 },
  legend: { alignSelf: 'stretch', gap: 2 },
  legendBeside: { flex: 1, minWidth: DONUT_LEGEND_MIN },
  row: { height: LEGEND_ROW, paddingHorizontal: 8, flexDirection: 'row', alignItems: 'center', gap: 10 },
  name: { flex: 1, minWidth: 0, fontSize: 13 },
  part: { fontSize: 13 },
  number: { fontVariant: ['tabular-nums'] },
  value: { maxWidth: 96, flexShrink: 0 },
  share: { width: SHARE_WIDTH, textAlign: 'right', flexShrink: 0 },
});
