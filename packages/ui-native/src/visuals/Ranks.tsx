import { StyleSheet, Text, View } from 'react-native';
import { chartHues, NO_DATA, rankRows } from '@minicode/core';
import type { ChartBlock } from '@minicode/protocol';
import { chartLegend } from './AxisChart';
import { Empty, Frame } from './Frame';
import type { VisualInk } from './look';

const ROW = 30;
const BAR = 10;
const BAR_END = 3;
const NAME_SHARE = '42%';
const VALUE_WIDTH = 52;
const VALUE_MAX = 104;
const SEGMENT_GAP = 2;

export function Ranks({ chart, title, ink }: { chart: ChartBlock; title?: string | null; ink: VisualInk }) {
  const colors = chartHues(chart).map(ink.hue);
  const { stacked, rows } = rankRows(chart);
  const empty = rows.length === 0 || chart.series.length === 0 || chart.series.every(series => series.values.length === 0);
  const valueWidth = Math.min(VALUE_MAX, Math.max(VALUE_WIDTH, ...rows.map(row => row.reading.length * 7.5 + 4)));
  return <Frame title={title} legend={chartLegend(chart, colors, ink)} ink={ink}>
    <View style={styles.body}>
      {empty ? <Empty text={NO_DATA} height={ROW * 3} ink={ink} /> : rows.map((row, index) => <View key={index} testID="visual-rank" style={styles.row}>
        <Text numberOfLines={1} style={[ink.fonts.mono, styles.name, { color: ink.textSecondary }]}>{row.name}</Text>
        <View style={styles.bars}>
          {stacked
            ? <View style={styles.stack}>{row.segments.filter(segment => segment.fraction > 0).map(segment => <View key={segment.series} style={{ height: BAR, width: `${segment.fraction * 100}%`, backgroundColor: colors[segment.series] }} />)}</View>
            : row.segments.map(segment => <View key={segment.series} style={{ height: BAR, width: `${segment.fraction * 100}%`, borderTopRightRadius: BAR_END, borderBottomRightRadius: BAR_END, backgroundColor: colors[segment.series] }} />)}
        </View>
        <Text numberOfLines={1} style={[ink.fonts.regular, styles.value, { width: valueWidth, color: ink.text }]}>{row.reading}</Text>
      </View>)}
    </View>
  </Frame>;
}

const styles = StyleSheet.create({
  body: { paddingHorizontal: 6, paddingTop: 4, paddingBottom: 8 },
  row: { minHeight: ROW, paddingHorizontal: 8, paddingVertical: 4, flexDirection: 'row', alignItems: 'center', gap: 12 },
  name: { width: NAME_SHARE, fontSize: 12.5 },
  bars: { flex: 1, minWidth: 0, gap: SEGMENT_GAP },
  stack: { flexDirection: 'row', gap: SEGMENT_GAP, borderTopRightRadius: BAR_END, borderBottomRightRadius: BAR_END, overflow: 'hidden' },
  value: { textAlign: 'right', fontSize: 12.5, fontVariant: ['tabular-nums'] },
});
