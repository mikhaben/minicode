import { type ReactNode } from 'react';
import { Pressable, StyleSheet, View } from 'react-native';
import type { ThemeTokens } from '@minicode/theme';
import { radius } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';


/**
 * One pick among glyphs: a project's mascot and color, a machine's icon, the accent. Rows of
 * `columns` equal square cells span the width, each glyph centered in its cell. A `tile` sits on a
 * fill and takes the selection fill and ring (mockup `.igrid`); a `swatch` is round and takes a
 * ring (mockup `.swatches`). Every state keeps one border width, so a pick never moves its glyph.
 *
 * The rows are built here rather than wrapped: Yoga's stretch pass over a wrapped line leaves a
 * percentage-wide square cell shorter than wide, with its glyph on the bottom edge.
 */
export function PickerGrid<T>({ options, value, columns, variant = 'tile', onChange, glyph }: {
  options: readonly { value: T; label: string }[]; value: T | undefined; columns: number; variant?: 'tile' | 'swatch';
  onChange: (value: T) => void; glyph: (value: T, selected: boolean) => ReactNode;
}) {
  const styles = useStyles(makeStyles);
  const rows: (typeof options)[] = [];
  for (let start = 0; start < options.length; start += columns) rows.push(options.slice(start, start + columns));
  return <View accessibilityRole="radiogroup" style={styles.grid}>
    {rows.map(row => <View key={row[0].label} style={styles.row}>
      {row.map(option => {
        const on = option.value === value;
        return <Pressable key={option.label} accessibilityRole="radio" accessibilityLabel={option.label} accessibilityState={{ checked: on }} onPress={() => onChange(option.value)}
          style={({ pressed }) => [styles.cell, styles[variant], on ? styles[`${variant}On`] : pressed && variant === 'tile' && styles.pressed]}>
          {glyph(option.value, on)}
        </Pressable>;
      })}
      {Array.from({ length: columns - row.length }, (_, index) => <View key={index} style={[styles.cell, styles[variant], styles.spacer]} />)}
    </View>)}
  </View>;
}

/** A swatch's color, filling its cell inside the ring. */
export function SwatchColor({ color }: { color: string }) {
  const styles = useStyles(makeStyles);
  return <View style={[styles.color, { backgroundColor: color }]} />;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  grid: { gap: 6 },
  row: { flexDirection: 'row', gap: 6 },
  cell: { flex: 1, aspectRatio: 1, alignItems: 'center', justifyContent: 'center' },
  tile: { borderRadius: radius.md, borderWidth: 1.5, borderColor: 'transparent', backgroundColor: theme.fillSubtle },
  tileOn: { backgroundColor: theme.fillSelected, borderColor: theme.textTertiary },
  pressed: { backgroundColor: theme.fillHover },
  swatch: { borderRadius: radius.pill, borderWidth: 2, borderColor: 'transparent', padding: 2 },
  swatchOn: { borderColor: theme.text },
  color: { alignSelf: 'stretch', flex: 1, borderRadius: radius.pill },
  /** An empty slot in a short last row, with the variant's border and padding: Yoga grows a flex cell from those, so a bare slot would come out narrower. */
  spacer: { backgroundColor: 'transparent' },
});
