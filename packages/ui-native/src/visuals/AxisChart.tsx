import { StyleSheet, Text, View } from 'react-native';
import Svg, { Circle, Line, Path, Text as SvgText } from 'react-native-svg';
import { axisPlot, chartHues, NO_DATA, VISUAL_CHART, withAlpha, type PlotBar } from '@minicode/core';
import type { ChartBlock } from '@minicode/protocol';
import { BODY_PAD_X, Empty, Frame, Legend } from './Frame';
import type { VisualInk } from './look';

const TICK_SIZE = 11;
const LABEL_SIZE = 11.5;
const LINE_WIDTH = 2;
const DOT = 3.5;
const DOT_RING = 2;
const REFERENCE_PAD = 4;
const REFERENCE_LINE = 15;
const REFERENCE_BASELINE = 11.5;

function barPath({ x, y, width, height, radius }: PlotBar): string {
  const r = Math.min(radius, width / 2, height);
  if (r <= 0) return `M${x} ${y}h${width}v${height}h${-width}Z`;
  return `M${x} ${y + height}V${y + r}Q${x} ${y} ${x + r} ${y}H${x + width - r}Q${x + width} ${y} ${x + width} ${y + r}V${y + height}Z`;
}

export function chartLegend(chart: ChartBlock, colors: readonly string[], ink: VisualInk) {
  return chart.series.length >= 2 ? <Legend entries={chart.series.map((series, index) => ({ name: series.name, color: colors[index] }))} ink={ink} /> : undefined;
}

export function AxisChart({ chart, title, width, ink }: { chart: ChartBlock; title?: string | null; width: number; ink: VisualInk }) {
  const colors = chartHues(chart).map(ink.hue);
  const plotWidth = Math.max(0, width - 2 * BODY_PAD_X);
  const plot = plotWidth > 0 ? axisPlot(chart, plotWidth) : undefined;
  const font = ink.fonts.regular.fontFamily;
  return <Frame title={title} legend={chartLegend(chart, colors, ink)} ink={ink}>
    <View style={{ paddingHorizontal: BODY_PAD_X, paddingTop: 8, paddingBottom: 14 }}>
      <View style={{ height: VISUAL_CHART.height }}>
        {plot && <Svg testID="visual-plot" width={plotWidth} height={VISUAL_CHART.height}>
          {plot.ticks.map(tick => <Line key={`t${tick.value}`} x1={VISUAL_CHART.left} x2={plotWidth - plot.right} y1={Math.floor(tick.y) + 0.5} y2={Math.floor(tick.y) + 0.5} stroke={tick.value === 0 ? ink.baseline : ink.grid} strokeWidth={1} />)}
          {plot.ticks.map(tick => <SvgText key={`n${tick.value}`} x={VISUAL_CHART.left - 8} y={tick.y + 3.5} fontSize={TICK_SIZE} fontFamily={font} fill={ink.faint} textAnchor="end">{tick.text}</SvgText>)}
          {plot.bars.map((bar, index) => <Path key={`b${index}`} testID="visual-bar" d={barPath(bar)} fill={colors[bar.series]} />)}
          {plot.kind === 'area' && plot.lines.map(line => line.points.length > 1 && <Path key={`a${line.series}`} d={`M${line.points[0].x} ${plot.baseline}${line.points.map(point => `L${point.x} ${point.y}`).join('')}L${line.points[line.points.length - 1].x} ${plot.baseline}Z`} fill={withAlpha(colors[line.series], VISUAL_CHART.areaOpacity)} />)}
          {plot.lines.map(line => line.points.length > 1 && <Path key={`l${line.series}`} testID="visual-line" d={line.points.map((point, index) => `${index ? 'L' : 'M'}${point.x} ${point.y}`).join('')} stroke={colors[line.series]} strokeWidth={LINE_WIDTH} strokeLinejoin="round" strokeLinecap="round" fill="none" />)}
          {plot.lines.map(line => {
            const last = line.points[line.points.length - 1];
            return last && <Circle key={`d${line.series}`} cx={last.x} cy={last.y} r={DOT} fill={colors[line.series]} stroke={ink.ground} strokeWidth={DOT_RING} />;
          })}
          {plot.reference && <Line x1={plot.reference.from} x2={plot.reference.to} y1={Math.floor(plot.reference.y) + 0.5} y2={Math.floor(plot.reference.y) + 0.5} stroke={ink.reference} strokeWidth={1} />}
          {plot.labels.map((label, index) => <SvgText key={`x${index}`} testID="visual-x-label" x={label.x} y={VISUAL_CHART.height - 8} fontSize={LABEL_SIZE} fontFamily={font} fill={ink.muted} textAnchor={label.anchor}>{label.text}</SvgText>)}
        </Svg>}
        {plot?.reference && <Text testID="visual-reference-label" numberOfLines={1} style={[ink.fonts.regular, styles.reference, { left: plot.reference.textX - REFERENCE_PAD, maxWidth: plotWidth - plot.reference.textX + REFERENCE_PAD, top: plot.reference.textY - REFERENCE_BASELINE, color: ink.muted, backgroundColor: ink.surface }]}>{plot.reference.text}</Text>}
        {plot?.empty && <View style={{ position: 'absolute', top: 0, left: 0, right: 0, bottom: 0 }}><Empty text={NO_DATA} height={VISUAL_CHART.height} ink={ink} /></View>}
      </View>
    </View>
  </Frame>;
}

const styles = StyleSheet.create({
  reference: { position: 'absolute', paddingHorizontal: REFERENCE_PAD, borderRadius: REFERENCE_PAD, fontSize: LABEL_SIZE, lineHeight: REFERENCE_LINE, overflow: 'hidden' },
});
