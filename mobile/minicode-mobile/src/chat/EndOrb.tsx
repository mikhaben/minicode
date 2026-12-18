import { memo, useEffect, useState } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import type { ThemeTokens } from '@minicode/theme';
import { Orb } from '../orb/Orb';
import { MORPH, type OrbState } from '../orb/orbModel';
import { font } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';
import { FEED_ORB } from './TurnLine';
import type { AgentTurnView } from './turns';

export type TurnOrb = { state: OrbState; inStepWith: string };

export const FEED_ORB_AT_REST = 20;
const DONE_HOLD = 1.4;
const DONE_HELD_MS = (MORPH + DONE_HOLD) * 1000;

function doneFor(turn: AgentTurnView, now: number): number {
  const ended = turn.startedAt != null && turn.durationMs != null ? turn.startedAt + turn.durationMs : undefined;
  return ended === undefined ? 0 : Math.max(0, DONE_HELD_MS - (now - ended));
}

function useSettledState(turn: AgentTurnView, state: OrbState): OrbState {
  const [held, setHeld] = useState(() => state === 'done' && doneFor(turn, Date.now()) > 0);
  useEffect(() => {
    if (!held) return;
    const timer = setTimeout(() => setHeld(false), doneFor(turn, Date.now()));
    return () => clearTimeout(timer);
  }, [held, turn]);
  return state === 'done' && !held ? 'idle' : state;
}

export const FootOrb = memo(function FootOrb({ turn, orb }: { turn: AgentTurnView; orb: TurnOrb }) {
  const shown = useSettledState(turn, orb.state);
  return <View testID="foot-orb" style={styles.slot}>
    <Orb testID={`foot-orb-${shown}`} state={shown} size={shown === 'idle' ? FEED_ORB_AT_REST : FEED_ORB} inStepWith={orb.inStepWith} />
  </View>;
});

export const EndLine = memo(function EndLine({ orb, word }: { orb: TurnOrb; word: string }) {
  const themed = useStyles(makeStyles);
  return <View testID="end-line" accessible accessibilityLabel={word} style={themed.line}>
    <Orb testID={`end-orb-${orb.state}`} state={orb.state} size={FEED_ORB} inStepWith={orb.inStepWith} />
    <Text numberOfLines={1} style={themed.word}>{word}</Text>
  </View>;
});

const styles = StyleSheet.create({
  slot: { width: FEED_ORB, height: FEED_ORB, alignItems: 'center', justifyContent: 'center' },
});
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  line: { flexDirection: 'row', alignItems: 'center', gap: 10, minHeight: FEED_ORB },
  word: { flexShrink: 1, color: theme.textTertiary, fontSize: font.bodySmall },
});
