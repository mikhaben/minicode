import { Pressable, StyleSheet, Text, View } from 'react-native';
import type { SessionRowStatus } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import { RowLine } from '../features/home/RowBody';
import { useStyles } from '../theme/ThemeProvider';
import { font, radius } from '../theme/type';
import { StatusDot } from '../ui/StatusDot';

const STATUS_MAX_WIDTH = '52%';

export function SheetRow({ title, tag, indicator, shown, onPress }: {
  title: string; tag?: string; indicator: SessionRowStatus; shown: string; onPress?: () => void;
}) {
  const styles = useStyles(makeStyles);
  const body = <RowLine title={title} trailMaxWidth={STATUS_MAX_WIDTH} trail={<>
    {tag && <Text numberOfLines={1} style={styles.meta}>{tag}</Text>}
    {indicator === 'idle' ? <Text numberOfLines={1} style={styles.meta}>{shown}</Text>
      : <StatusDot status={indicator} label={shown} accessibilityLabel={shown} />}
  </>} />;
  const label = [title, tag, shown].filter(Boolean).join(', ');
  return onPress ? <Pressable accessibilityRole="button" accessibilityLabel={label} onPress={onPress}
    style={({ pressed }) => [styles.row, pressed && styles.pressed]}>{body}</Pressable>
    : <View accessibilityLabel={label} style={styles.row}>{body}</View>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  row: { marginTop: 2, borderRadius: radius.md },
  pressed: { backgroundColor: theme.surfacePress },
  meta: { flexShrink: 1, color: theme.textTertiary, fontSize: font.meta, fontVariant: ['tabular-nums'] },
});
