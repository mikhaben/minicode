import { memo, useContext } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { handoffLabel, isAgentReport } from '@minicode/core';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import { font } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { HarnessLogo } from '../ui/HarnessLogo';
import { Icon } from '../ui/Icon';
import { useChat } from './chatContext';
import { userBubbleWidth } from '@minicode/ui-native';
import { HostDraftActions } from './HostDraftActions';
import type { UserTurnView } from './turns';
import { AgentReportContext } from './AgentRows';
import { FeedDivider } from './FeedDivider';
import { FEED_GAP } from './feedSpace';
import { AgentTalk } from './AgentTalk';
import { AgentSenderLine } from './AgentSenderLine';
import { AgentReports } from './AgentReport';
import { UserBubble } from './UserBubble';
import type { FeedUserTurn } from './agentMessageTurns';


/** Where a turn on a switched-to harness picked the conversation up from (D243). */
function Handoff({ handoff }: { handoff: NonNullable<UserTurnView['block']['handoff']> }) {
  const theme = useTheme();
  return <FeedDivider icon={<HarnessLogo harness={handoff.from} size={font.meta} color={theme.textTertiary} />}>{handoffLabel(handoff)}</FeedDivider>;
}

export const UserTurn = memo(function UserTurn({ turn, editable }: { turn: FeedUserTurn; editable: boolean }) {
  const styles = useStyles(makeStyles);
  const chat = useChat();
  const { block, envelope, packet } = turn;
  const placement = useContext(AgentReportContext);
  const actor = block.actor ?? block.turn?.provenance?.initiatedBy;
  const incoming = !!envelope || actor?.kind === 'agent';
  const reports = block.agentMessages?.filter(message => isAgentReport(message) && !placement?.rowed?.has(message.from));
  const steered = !block.turn && !block.draft;
  const edit = editable && !turn.local && !block.draft && !incoming;
  const theme = useTheme();
  if (packet || (!envelope && actor?.kind === 'agent')) return <View style={styles.group}>
    {block.handoff && <Handoff handoff={block.handoff} />}
    <AgentTalk packet={packet ?? { talks: [{ message: { from: actor?.sessionId ?? undefined, to: chat.sessionId, body: block.text }, block }], pending: false }} />
  </View>;
  return <View style={styles.group}>
    {block.handoff && <Handoff handoff={block.handoff} />}
    {reports && reports.length > 0 && <AgentReports messages={reports} />}
    <View testID="user-turn-column" style={[styles.turn, incoming ? styles.agentTurn : { maxWidth: userBubbleWidth(block.text) }]}>
    {envelope ? <View style={styles.messages}>{block.agentMessages!.filter(message => !isAgentReport(message)).map((message, index) => <View key={message.deliveryId ?? index} style={styles.message}>
      <AgentSenderLine machineKey={chat.machineKey} from={message.from} to={message.to} automation={message.automation} />
      <UserBubble machineKey={chat.machineKey} block={index === 0 ? block : { text: message.body }} text={message.body} incoming />
    </View>)}</View> : <UserBubble machineKey={chat.machineKey} block={block} pending={!!turn.local} />}
    {(steered || edit) && <View style={styles.after}>
      {steered && <Text style={styles.tag}>Steered</Text>}
      {edit && <Pressable accessibilityRole="button" accessibilityLabel="Edit and resend" hitSlop={8} onPress={() => chat.editLast(block.text)} style={({ pressed }) => pressed && styles.pressed}>
        <Icon name="pencil" size={15} color={theme.textTertiary} />
      </Pressable>}
    </View>}
    {block.draft && <HostDraftActions block={block} />}
    </View>
  </View>;
});

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  group: { gap: FEED_GAP.related },
  messages: { maxWidth: '100%', alignItems: 'flex-start', gap: FEED_GAP.related },
  message: { maxWidth: '100%', alignItems: 'flex-start', gap: FEED_GAP.label },
  turn: { alignSelf: 'flex-end', alignItems: 'flex-end', gap: FEED_GAP.label },
  after: { flexDirection: 'row', alignItems: 'center', gap: 10 },
  pressed: { opacity: OPACITY.pressed },
  agentTurn: { alignSelf: 'flex-start', maxWidth: '86%', alignItems: 'flex-start' },
  tag: { flexShrink: 1, color: theme.textTertiary, fontSize: font.meta },
});
