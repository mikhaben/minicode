import type { ReactNode } from 'react';
import { StyleSheet, Text, View, type StyleProp, type ViewStyle } from 'react-native';
import type { VisualInk } from './look';

export const BODY_PAD_X = 14;
const SWATCH = 8;
const SWATCH_RADIUS = 2;

export function Frame({ title, legend, ink, style, children }: { title?: string | null; legend?: ReactNode; ink: VisualInk; style?: StyleProp<ViewStyle>; children: ReactNode }) {
  return <View style={[styles.frame, { borderRadius: ink.radius, backgroundColor: ink.frame, borderColor: ink.frameRing }, style]}>
    {(title || legend) && <View style={styles.header}>
      {title ? <Text numberOfLines={1} style={[ink.fonts.semibold, styles.title, { color: ink.text }]}>{title}</Text> : <View />}
      {legend}
    </View>}
    {children}
  </View>;
}

export function Swatch({ color, size = SWATCH, radius = SWATCH_RADIUS }: { color: string; size?: number; radius?: number }) {
  return <View style={{ width: size, height: size, borderRadius: radius, backgroundColor: color }} />;
}

export function Legend({ entries, ink }: { entries: { name: string; color: string }[]; ink: VisualInk }) {
  return <View style={styles.legend}>
    {entries.map((entry, index) => <View key={index} style={styles.chip}>
      <Swatch color={entry.color} />
      <Text numberOfLines={1} style={[ink.fonts.regular, styles.chipText, { color: ink.textSecondary }]}>{entry.name}</Text>
    </View>)}
  </View>;
}

export function Empty({ text, height, ink }: { text: string; height: number; ink: VisualInk }) {
  return <View style={[styles.empty, { height }]}>
    <Text style={[ink.fonts.regular, styles.small, { color: ink.muted }]}>{text}</Text>
  </View>;
}

export function PlainLine({ text, ink }: { text: string; ink: VisualInk }) {
  return <Text style={[ink.fonts.regular, styles.small, { color: ink.muted }]}>{text}</Text>;
}

const styles = StyleSheet.create({
  frame: { borderWidth: 1, overflow: 'hidden' },
  header: { minHeight: 40, paddingTop: 8, paddingLeft: BODY_PAD_X, paddingRight: 10, flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', flexWrap: 'wrap', columnGap: 10 },
  title: { flexShrink: 1, fontSize: 13.5 },
  legend: { flexDirection: 'row', flexWrap: 'wrap', justifyContent: 'flex-end', gap: 2, flexShrink: 1 },
  chip: { height: 24, paddingHorizontal: 8, flexDirection: 'row', alignItems: 'center', gap: 6 },
  chipText: { fontSize: 12 },
  empty: { alignItems: 'center', justifyContent: 'center' },
  small: { fontSize: 13 },
});
