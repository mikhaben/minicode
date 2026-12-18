import { memo, useId, useState } from 'react';
import { StyleSheet, View } from 'react-native';
import Svg, { Circle, Defs, Line, LinearGradient, Path, Stop } from 'react-native-svg';
import { useTheme } from '../../../theme/ThemeProvider';


const STROKE = 2;
const DOT = 3;

/**
 * Load over the samples received while the monitor is open (D11), across the whole width on a
 * fixed 0–100 scale: the oldest sample at the left edge, the newest at the right. Once the history
 * holds its two minutes (`MONITOR_HISTORY`), each new sample moves the line a step left.
 */
export const Sparkline = memo(function Sparkline({ values, color, height }: { values: readonly number[]; color: string; height: number }) {
  const theme = useTheme();
  const [width, setWidth] = useState(0);
  const gradient = `spark${useId().replace(/[^a-zA-Z0-9]/g, '')}`;
  const top = DOT, bottom = height - DOT;
  const left = DOT, right = width - DOT;
  const samples = values.length === 1 ? [values[0], values[0]] : values;
  const step = (right - left) / Math.max(1, samples.length - 1);
  const points = samples.map((value, index) => ({
    x: left + index * step,
    y: bottom - (bottom - top) * Math.min(100, Math.max(0, value)) / 100,
  }));
  const line = points.map((point, index) => `${index ? 'L' : 'M'}${point.x.toFixed(1)},${point.y.toFixed(1)}`).join('');
  const last = points.at(-1);
  return <View accessibilityElementsHidden importantForAccessibility="no-hide-descendants" style={[styles.box, { height }]}
    onLayout={event => { const next = Math.round(event.nativeEvent.layout.width); if (next !== width) setWidth(next); }}>
    {width > 0 && <Svg width={width} height={height}>
      <Defs>
        <LinearGradient id={gradient} x1="0" y1="0" x2="0" y2="1">
          <Stop offset="0" stopColor={color} stopOpacity={0.26} />
          <Stop offset="1" stopColor={color} stopOpacity={0} />
        </LinearGradient>
      </Defs>
      <Line x1={0} x2={width} y1={height - 0.5} y2={height - 0.5} stroke={theme.strokeSeparator} strokeWidth={1} />
      {points.length > 1 && <Path d={`${line}L${last!.x.toFixed(1)},${height}L${points[0].x.toFixed(1)},${height}Z`} fill={`url(#${gradient})`} />}
      {points.length > 1 && <Path d={line} stroke={color} strokeWidth={STROKE} strokeLinejoin="round" strokeLinecap="round" fill="none" />}
      {last && <Circle cx={last.x} cy={last.y} r={DOT} fill={color} />}
    </Svg>}
  </View>;
});
const styles = StyleSheet.create({
  box: { alignSelf: 'stretch' },
});
