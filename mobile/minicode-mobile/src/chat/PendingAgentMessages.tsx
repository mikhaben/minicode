import { Fragment, useContext } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { isAgentReport } from '@minicode/core';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import type { AgentMessage, HostSession } from '@minicode/protocol';
import { useClient } from '../app/ClientContext';
import { type LoadState } from '../app/types';
import { operationKey } from '../data/commands';
import { useMachineOpen } from '../data/machines';
import { font } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';
import { AgentReports } from './AgentReport';
import { AgentReportContext } from './AgentRows';
import { AgentSenderLine } from './AgentSenderLine';
import { useChat } from './chatContext';
import { pausedOf, QueuePaused } from './QueueStrip';
import { UserBubble } from './UserTurn';
import type { AgentQueueControl, PendingAgentQueue } from './agentMessageTurns';


export function PendingAgentMessages({ queue, reports, state, value }: {
  queue: readonly PendingAgentQueue[]; reports: readonly AgentMessage[]; state: LoadState<HostSession>; value: HostSession;
}) {
  const styles = useStyles(makeStyles);
  const { machineKey } = useChat();
  const rowed = useContext(AgentReportContext)?.rowed;
  const online = useMachineOpen(machineKey);
  const paused = pausedOf(state);
  const own = value.session.queuedMessages?.some(message => !message.agentMessages?.length);
  const incoming = queue.map(({ message, steer, uncertain, reports, discardOnPacket }) => ({
    message, steer, uncertain,
    discardable: !discardOnPacket && !value.archived && (uncertain || (paused && !steer)),
    envelopes: reports.filter(envelope => uncertain || (paused && !steer) || !isAgentReport(envelope) || !rowed?.has(envelope.from)),
  })).filter(item => item.envelopes.length || item.discardable);
  const deferred = reports.filter(message => !rowed?.has(message.from));
  const showPause = paused && queue.length > 0 && !own && (incoming.length > 0 || queue.some(item => item.discardOnPacket));
  if (!incoming.length && !deferred.length && !showPause) return null;
  return <View testID="pending-agent-messages" style={styles.list}>
    {showPause && <QueuePaused disabled={!online || state.kind !== 'ready'} resumable={!value.archived} uncertain={!!value.session.uncertainQueueIds?.length} />}
    {incoming.map(({ message, steer, uncertain, discardable, envelopes }) => {
      const reports = envelopes.filter(isAgentReport);
      const others = envelopes.filter(envelope => !isAgentReport(envelope));
      return <Fragment key={message.id}>
        {reports.length > 0 && <AgentReports messages={reports} queued={!steer} />}
        {others.length > 0 && <View style={styles.message}>
          {others.map((envelope, at) => <Fragment key={at}>
            <AgentSenderLine machineKey={machineKey} from={envelope.from} to={envelope.to} automation={envelope.automation} />
            <UserBubble machineKey={machineKey} block={at === 0 && !reports.length ? message : { text: envelope.body }} text={envelope.body} incoming />
          </Fragment>)}
          {!steer && !uncertain && <Text style={styles.tag}>Queued</Text>}
        </View>}
        {discardable && <PendingAgentDiscard id={message.id} uncertain={uncertain} count={message.agentMessages?.length} />}
      </Fragment>;
    })}
    {deferred.length > 0 && <AgentReports messages={deferred} queued />}
  </View>;
}

export function PendingAgentDiscard({ id, uncertain, count, showLabel = true }: AgentQueueControl & { showLabel?: boolean }) {
  const styles = useStyles(makeStyles);
  const { machineKey, sessionId } = useChat();
  const { client } = useClient();
  const online = useMachineOpen(machineKey);
  const label = count !== undefined && count > 1 ? `Discard all ${count}` : 'Discard';
  const discard = () => {
    void client.execute(operationKey(machineKey, `queue.remove:${sessionId}:${id}`), 'sessions.queue.remove', { sessionId, queueId: id }, { machine: machineKey });
  };
  return <View style={styles.discard}>
    {uncertain && showLabel && <Text style={styles.tag}>Delivery uncertain</Text>}
    <Pressable accessibilityRole="button" accessibilityLabel={label} accessibilityState={{ disabled: !online }} disabled={!online} hitSlop={8} onPress={discard}>
      <Text style={[styles.action, !online && styles.disabled]}>{label}</Text>
    </Pressable>
  </View>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  /** The transcript's gap between turns, under each message and the last. */
  list: { gap: 10, paddingBottom: 10 },
  /** `UserTurn`'s column. */
  message: { alignSelf: 'flex-start', maxWidth: '86%', alignItems: 'flex-start', gap: 6 },
  tag: { color: theme.textTertiary, fontSize: font.meta },
  discard: { alignSelf: 'flex-start', flexDirection: 'row', alignItems: 'center', gap: 10 },
  action: { color: theme.text, fontSize: font.meta, fontWeight: '600' },
  disabled: { opacity: OPACITY.disabled },
});
