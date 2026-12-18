import { StyleSheet, Text, View } from 'react-native';
import * as Haptics from 'expo-haptics';
import type { SessionRef } from '@minicode/client';
import { useStoreSelector } from '@minicode/client/react';
import { harnessTitle, stoppedBeforeSending, type AgentTurnView } from '@minicode/core';
import { canRetryTurn, distinctErrorDetail } from '@minicode/minibot';
import { Button } from '../ui/Button';
import { Icon } from '../ui/Icon';
import { type } from '../theme/type';
import { colors, themed } from '../theme/tokens';
import { refKey } from '../app/source';
import { useRuntime } from './runtime';
import { Note } from './Note';
import { UsageLimit } from './UsageLimit';

export function TurnErrors({ turn, target, retryableId, enabled }: { turn: AgentTurnView; target: SessionRef; retryableId?: string; enabled: boolean }) {
  const { source } = useRuntime(), key = `${refKey(target)}:retry`;
  const outcome = useStoreSelector(source.client.commands, values => values.get(key));
  const sending = useStoreSelector(source.client.commands, values => values.get(`${refKey(target)}:send`));
  const retryable = canRetryTurn(turn, retryableId), disabled = !enabled || outcome?.kind === 'pending' || outcome?.kind === 'uncertain' || sending?.kind === 'pending' || sending?.kind === 'uncertain';
  const detail = turn.error && distinctErrorDetail(turn.error);
  const notSent = stoppedBeforeSending(turn.user?.turn);
  const harness = harnessTitle(turn.harness);
  const title = turn.error?.startTimedOut ? `${harness} didn’t start` : `${harness} couldn't finish`;
  return <>
    {turn.notices?.map(notice => notice.kind === 'interrupt' ? <Note key={notice.id} text={notice.text} />
      : <View key={notice.id} accessibilityLabel="Error" style={styles.card}>
        <View accessible accessibilityRole="alert" style={styles.header}><Icon name="circle-alert" size={17} color={colors.attn} /><Text selectable style={styles.notice}>{notice.text}</Text></View>
      </View>)}
    {!turn.continues && (turn.error || notSent) && <View accessibilityLabel={notSent ? 'Message not sent' : 'Turn failed'} style={styles.card}>
      <View accessible accessibilityRole="alert">
        <View style={styles.header}><Icon name="circle-alert" size={17} color={colors.attn} /><Text style={styles.title}>{notSent ? 'Stopped before sending' : title}</Text></View>
        <Text selectable style={styles.text}>{notSent ? 'The model did not receive this message.' : turn.error?.message}</Text>{detail && <Text selectable style={styles.text}>{detail}</Text>}
      </View>
      {retryable && <View style={styles.buttons}><Button label={notSent ? 'Resend' : 'Retry'} disabled={disabled} onPress={() => {
        if (disabled || !turn.user) return;
        void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
        return source.client.commands.execute(key, target.environmentId, 'sessions.send', { sessionId: target.sessionId, text: turn.user.text, ...(turn.user.attachments?.length ? { attachments: turn.user.attachments } : {}) }).then(() => {});
      }} /></View>}
    </View>}
    {!turn.continues && turn.limit && <UsageLimit limit={turn.limit} harness={turn.harness} target={target} enabled={enabled} />}
  </>;
}

/** The desktop's .turn-error (apps/minibot-pc/src/live/TurnErrors.css): Minicode iOS FailedCard.tsx's error tint in Mini's Night colors. */
const styles = themed(() => StyleSheet.create({
  card: { alignSelf: 'stretch', borderRadius: 14, padding: 16, borderWidth: 1, backgroundColor: `${colors.attn}0f`, borderColor: `${colors.attn}38` },
  header: { flexDirection: 'row', alignItems: 'center', gap: 8 },
  title: { ...type.label, flex: 1 },
  text: { ...type.body, color: colors.ink2, marginTop: 8, fontSize: 14.5, lineHeight: 21 },
  notice: { ...type.body, flex: 1, color: colors.ink2, fontSize: 14.5, lineHeight: 21 },
  buttons: { marginTop: 12 },
}));
