import { memo, useContext, useMemo } from 'react';
import { StyleSheet, Text, View, type StyleProp, type ViewStyle } from 'react-native';
import type { WorkStatus } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import { useMachineReconnecting } from '../data/machines';
import { font } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';
import { HarnessLogo } from '../ui/HarnessLogo';
import { ChatContext } from './chatContext';
import { turnStatus, type AgentTurnView } from './turns';
import { TICKER_LINE, WorkTicker } from './WorkTicker';
import { SignatureLine } from './SignatureLine';
import { feedOrbState, RECONNECTING_STATUS, SENDING_STATUS, sendingTurn } from '../orb/feedOrb';
import { Orb } from '../orb/Orb';


/** The 14 pt harness mark in the approved mobile feed's model pill (.tl .pill .lg). */
const LOGO = 14;

/**
 * The turn's status with its background work counted, not titled: "Background command…" without the
 * command, which would crowd the model out of a phone's line (owner, 2026-10-29). Agent rows keep the titles.
 */
function lineStatus(turn: AgentTurnView, reconnecting: boolean): WorkStatus {
  if (reconnecting && turn.state === 'running') return RECONNECTING_STATUS;
  if (sendingTurn(turn)) return SENDING_STATUS;
  const background = turn.background;
  if (!background || typeof background.tasks === 'number') return turnStatus(turn);
  return turnStatus({ ...turn, background: { ...background, tasks: background.tasks.length } });
}

export const FEED_ORB = 28;

export const TurnLine = memo(function TurnLine({ turn, reconnecting, inStepWith, style }: { turn: AgentTurnView; reconnecting?: boolean; inStepWith?: string; style?: StyleProp<ViewStyle> }) {
  const styles = useStyles(makeStyles);
  const machineKey = useContext(ChatContext)?.machineKey;
  const machineReconnecting = useMachineReconnecting(machineKey ?? '');
  const shownReconnecting = reconnecting ?? machineReconnecting;
  const status = useMemo(() => lineStatus(turn, shownReconnecting), [turn, shownReconnecting]);
  return <View testID="work-row" accessible accessibilityLabel={[status.label, turn.retry].filter(Boolean).join(', ')} accessibilityLiveRegion="polite" style={[styles.working, style]}>
    <Orb state={feedOrbState(turn, status, shownReconnecting)} size={FEED_ORB} inStepWith={inStepWith} />
    <View style={styles.status}>
      <WorkTicker status={status} style={styles.text} />
      {turn.retry && <>
        <Text style={[styles.text, styles.dot]}>·</Text>
        <Text numberOfLines={1} style={[styles.text, styles.retry]}>{turn.retry}</Text>
      </>}
    </View>
  </View>;
}, (previous, next) => {
  const a = previous.turn, b = next.turn;
  if (previous.style !== next.style || previous.reconnecting !== next.reconnecting || previous.inStepWith !== next.inStepWith
    || a.state !== b.state || a.retry !== b.retry || a.limit !== b.limit || a.compact !== b.compact) return false;
  const before = lineStatus(a, previous.reconnecting ?? false), after = lineStatus(b, next.reconnecting ?? false);
  return before.key === after.key && before.label === after.label && before.live === after.live && before.wave === after.wave
    && feedOrbState(a, before, previous.reconnecting) === feedOrbState(b, after, next.reconnecting);
});
/** A harness's own run's line, as a running turn's: "{logo} {model} · {status}", without a model the harness left unspecified. */
export const RunLine = memo(function RunLine({ harness, model, status, tag }: { harness: string; model?: string; status: WorkStatus; tag?: string }) {
  const styles = useStyles(makeStyles);
  return <View testID="run-line" accessible accessibilityLabel={[model, tag, status.label].filter(Boolean).join(', ')} accessibilityLiveRegion="polite" style={styles.row}>
    <SignatureLine icon={<HarnessLogo harness={harness} size={LOGO} />} name={model} status={<>
      {tag && <><Text style={[styles.text, status.key === 'failed' && styles.failed]}>{tag}</Text><Text style={[styles.text, styles.dot]}>·</Text></>}
      <WorkTicker status={status} style={[styles.text, status.key === 'failed' && styles.failed]} />
    </>} />
  </View>;
});
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  row: { minHeight: 28, marginBottom: -6 },
  working: { flexDirection: 'row', alignItems: 'center', gap: 10, minHeight: FEED_ORB },
  status: { flexDirection: 'row', alignItems: 'center', gap: 6, minWidth: 0, flexShrink: 1 },
  text: { color: theme.textTertiary, fontSize: font.bodySmall, lineHeight: TICKER_LINE },
  dot: { color: theme.textFaint },
  retry: { flexShrink: 1 },
  failed: { color: theme.failed },
});
