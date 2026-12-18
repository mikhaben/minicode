import { memo } from 'react';
import { Text, View } from 'react-native';
import * as Haptics from 'expo-haptics';
import { harnessTitle, stoppedBeforeSending } from '@minicode/core';
import { isKnownBlock, type HostSession } from '@minicode/protocol';
import { useClient } from '../app/ClientContext';
import { retained, type LoadState } from '../app/types';
import { operationKey, unresolved } from '../data/commands';
import { useConnection } from '../data/machines';
import { useSessionSelector } from '../data/sessionStore';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Button } from '../ui/Button';
import { Icon } from '../ui/Icon';
import { Orb } from '../orb/Orb';
import { makeCardStyles } from './cardStyles';
import { useChat } from './chatContext';
import type { TurnOrb } from './EndOrb';
import type { AgentTurnView } from './turns';
import { stageSessionMessage } from './stageSessionMessage';


const FAILURE_ORB = 21;

/** The id of the message that started the session's latest turn, while nothing runs; only that turn can be retried. */
function retryableOf(state: LoadState<HostSession>): string | undefined {
  const value = retained(state);
  if (!value || value.status === 'running' || value.session.busy) return undefined;
  const last = (value.session.blocks ?? []).filter(isKnownBlock).findLast(block => block.role === 'user' && !!block.turn);
  return last?.id;
}

export const FailedCard = memo(function FailedCard({ turn, orb }: { turn: AgentTurnView; orb?: TurnOrb }) {
  const styles = useStyles(makeCardStyles);
  const theme = useTheme();
  const chat = useChat();
  const { client, snapshot } = useClient();
  const online = useConnection(chat.machineKey)?.status.kind === 'open';
  const retryable = useSessionSelector(chat.machineKey, chat.sessionId, retryableOf);
  const ready = useSessionSelector(chat.machineKey, chat.sessionId, state => state.kind === 'ready');
  const sendKey = operationKey(chat.machineKey, `send:${chat.sessionId}`);
  const user = turn.user;
  const latest = !!user && !user.wake && retryable === user.id;
  const notSent = stoppedBeforeSending(user?.turn);
  const error = turn.error;
  const harness = harnessTitle(turn.harness);
  const title = error?.startTimedOut ? `${harness} didn’t start` : `${harness} couldn't finish`;
  function retry() {
    if (!user || !online || !ready) return;
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    stageSessionMessage(client, chat.machineKey, { sessionId: chat.sessionId, text: user.text, ...(user.attachments?.length ? { attachments: user.attachments } : {}) });
  }
  return <View accessibilityLabel={notSent ? 'Message not sent' : 'Turn failed'} style={[styles.card, { backgroundColor: `${theme.failed}0f`, borderColor: `${theme.failed}38` }]}>
    <View style={styles.header}>{orb ? <Orb testID={`failure-orb-${orb.state}`} state={orb.state} size={FAILURE_ORB} inStepWith={orb.inStepWith} /> : <Icon name="alert" size={17} color={theme.failed} />}<Text style={styles.title}>{notSent ? 'Stopped before sending' : title}</Text></View>
    <Text selectable style={styles.text}>{notSent ? 'The model did not receive this message.' : error?.message}</Text>
    {error?.detail?.trim() && error.detail.trim() !== error.message.trim() ? <Text selectable style={styles.text}>{error.detail}</Text> : null}
    {latest && <View style={styles.buttons}>
      <View style={styles.flex}><Button variant="primary" label={notSent ? 'Resend' : 'Retry'} disabled={!online || !ready || snapshot.dispatching.has(sendKey) || unresolved(snapshot.operations.get(sendKey))} onPress={retry} /></View>
    </View>}
  </View>;
});
