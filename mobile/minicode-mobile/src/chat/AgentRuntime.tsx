import { Pressable, StyleSheet, Text, View } from 'react-native';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import { font, radius } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';
import { HarnessMark, runtimeLine } from './AgentRows';

/** The pill's height and the composer Send/Stop's size (`ComposerField` `send`). */
const PILL = 44;
const ACTION = 34;

/**
 * Where a chat's composer would be on a harness's own run page (`RunScreen`): one pill with the
 * harness, model and effort running it and, when its profile lets the user stop it, the
 * composer's Stop (mock `subagent-pill` 01, owner 2026-10-26).
 */
export function RuntimePill({ harness, model, level, stop }: {
  harness: string; model?: string; level?: string; stop?: { disabled: boolean; onPress: () => void };
}) {
  const styles = useStyles(makeStyles);
  const [lead, ...rest] = runtimeLine(harness, model, level).split(' · ');
  return <View testID="agent-runtime" style={[styles.pill, stop && styles.withStop]}>
    <HarnessMark harness={harness} />
    <Text numberOfLines={1} style={styles.text}>
      <Text style={styles.lead}>{lead}</Text>
      {rest.map((part, index) => <Text key={index}><Text style={styles.dot}> · </Text>{part}</Text>)}
    </Text>
    {stop && <Pressable accessibilityRole="button" accessibilityLabel="Stop" accessibilityState={{ disabled: stop.disabled }} disabled={stop.disabled} onPress={stop.onPress}
      style={({ pressed }) => [styles.stop, stop.disabled && styles.disabled, pressed && styles.pressed]}>
      <View style={styles.square} />
    </Pressable>}
  </View>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  pill: { flexDirection: 'row', alignItems: 'center', gap: 6, alignSelf: 'flex-start', maxWidth: '100%', height: PILL, paddingLeft: 14, paddingRight: 16,
    borderRadius: radius.md, borderWidth: StyleSheet.hairlineWidth, borderColor: theme.strokeControl, backgroundColor: theme.fillSubtle },
  // Concentric with the Stop: 5 pt around a 34 pt button inside the 44 pt pill.
  withStop: { paddingRight: (PILL - ACTION) / 2 },
  text: { flexShrink: 1, color: theme.textTertiary, fontSize: font.button },
  lead: { color: theme.text, fontWeight: '500' },
  dot: { color: theme.strokeStrong },
  // `ComposerField` `send`, `sendOn` and `stop`.
  stop: { width: ACTION, height: ACTION, marginLeft: 4, borderRadius: radius.sm, alignItems: 'center', justifyContent: 'center', backgroundColor: theme.accent },
  square: { width: 11, height: 11, borderRadius: radius.xs, backgroundColor: theme.onAccent },
  disabled: { opacity: OPACITY.disabled },
  pressed: { opacity: OPACITY.pressed },
});
