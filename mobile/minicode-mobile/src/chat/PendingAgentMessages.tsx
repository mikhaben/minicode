import { Fragment } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import { isAgentReport } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import type { AgentMessage } from '@minicode/protocol';
import { font } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';
import { AgentDiscard, AgentQueueHeading } from './AgentQueueControls';
import { AgentReports } from './AgentReport';
import { AgentSenderLine } from './AgentSenderLine';
import { useChat } from './chatContext';
import { UserBubble } from './UserBubble';
import { FEED_GAP } from './feedSpace';
import type { AgentTalkHeading, PendingAgentQueue } from './agentMessageTurns';


export function PendingAgentMessages({ queue, reports, heading }: {
  queue: readonly PendingAgentQueue[]; reports: readonly AgentMessage[]; heading?: AgentTalkHeading;
}) {
  const styles = useStyles(makeStyles);
  const { machineKey } = useChat();
  return <View testID="pending-agent-messages" style={styles.list}>
    {heading && <AgentQueueHeading heading={heading} />}
    {queue.map(({ message, steer, uncertain, envelopes, discard }) => {
      const reports = envelopes.filter(isAgentReport);
      const others = envelopes.filter(envelope => !isAgentReport(envelope));
      return <Fragment key={message.id}>
        {reports.length > 0 && <AgentReports messages={reports} queued={!steer} />}
        {others.length > 0 && <View style={styles.message}>
          {others.map((envelope, at) => <View key={at} style={styles.labelled}>
            <AgentSenderLine machineKey={machineKey} from={envelope.from} to={envelope.to} automation={envelope.automation} />
            <UserBubble machineKey={machineKey} block={at === 0 && !reports.length ? message : { text: envelope.body }} text={envelope.body} incoming />
          </View>)}
          {!steer && !uncertain && <Text style={styles.tag}>Queued</Text>}
        </View>}
        {discard && <View style={styles.discard}>
          <Text style={styles.tag}>Delivery uncertain</Text>
          <AgentDiscard {...discard} />
        </View>}
      </Fragment>;
    })}
    {reports.length > 0 && <AgentReports messages={reports} queued />}
  </View>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  /** The transcript's gap between turns, under each message and the last. */
  list: { gap: FEED_GAP.related, paddingTop: FEED_GAP.speaker - FEED_GAP.related, paddingBottom: FEED_GAP.related },
  /** `UserTurn`'s column. */
  message: { alignSelf: 'flex-start', maxWidth: '86%', alignItems: 'flex-start', gap: FEED_GAP.related },
  labelled: { maxWidth: '100%', alignItems: 'flex-start', gap: FEED_GAP.label },
  tag: { color: theme.textTertiary, fontSize: font.meta },
  discard: { alignSelf: 'flex-start', flexDirection: 'row', alignItems: 'center', gap: 10 },
});
