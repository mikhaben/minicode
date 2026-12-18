import { useRef, type ReactNode } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { ScrollView } from 'react-native-gesture-handler';
import type { ThemeTokens } from '@minicode/theme';
import { radius, size, space } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';


/**
 * Segmented choices (mockup `.seg`): the chosen one, if any, on the selection fill; `wide` splits
 * the row evenly. `scroll` keeps each label whole on a row that scrolls sideways out to the
 * sheet's edges, and brings the chosen one into view when it first lays out.
 */
export function Seg<T extends string>({ options, value, onChange, wide = false, scroll = false, disabled = false }: {
  options: readonly { value: T; label: string; icon?: ReactNode; disabled?: boolean }[]; value: T | undefined; onChange: (value: T) => void; wide?: boolean; scroll?: boolean; disabled?: boolean;
}) {
  const styles = useStyles(makeStyles);
  const list = useRef<ScrollView>(null);
  const shown = useRef(false);
  const row = <View accessibilityRole="radiogroup" style={[styles.seg, wide && !scroll && styles.wide]}>
    {options.map(option => {
      const on = option.value === value;
      const off = disabled || !!option.disabled;
      return <Pressable key={option.value} accessibilityRole="radio" accessibilityLabel={option.label} accessibilityState={{ checked: on, disabled: off }} disabled={off}
        onPress={() => { if (!on) onChange(option.value); }}
        onLayout={scroll && on ? event => {
          if (shown.current) return;
          shown.current = true;
          list.current?.scrollTo({ x: Math.max(0, event.nativeEvent.layout.x - space.sheet), animated: false });
        } : undefined}
        style={({ pressed }) => [styles.option, wide && !scroll && styles.wideOption, on ? styles.on : pressed && styles.pressed]}>
        {option.icon}
        <Text numberOfLines={1} style={[styles.label, on && styles.onLabel, off && styles.offLabel]}>{option.label}</Text>
      </Pressable>;
    })}
  </View>;
  if (!scroll) return row;
  return <ScrollView ref={list} horizontal showsHorizontalScrollIndicator={false} style={styles.bleed} contentContainerStyle={styles.bleedContent}>{row}</ScrollView>;
}
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  seg: { flexDirection: 'row', gap: 2 },
  wide: { alignSelf: 'stretch' },
  option: { flexDirection: 'row', gap: 6, height: size.seg, paddingHorizontal: 11, borderRadius: radius.sm, alignItems: 'center', justifyContent: 'center' },
  wideOption: { flex: 1, minWidth: 0 },
  on: { backgroundColor: theme.fillSelected },
  pressed: { backgroundColor: theme.fillSubtle },
  label: { color: theme.textTertiary, fontSize: 13.5, fontWeight: '500' },
  onLabel: { color: theme.text },
  offLabel: { color: theme.textFaint },
  // A ScrollView shrinks by default, so a sheet whose list overflows would clip the tabs.
  bleed: { marginHorizontal: -space.sheet, flexGrow: 0, flexShrink: 0 },
  bleedContent: { paddingHorizontal: space.sheet },
});
