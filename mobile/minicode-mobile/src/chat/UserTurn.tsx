import { memo, useContext, useMemo } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { handoffLabel, isAgentReport, readableAutomationText } from '@minicode/core';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import type { AgentMessage } from '@minicode/protocol';
import { font, lineHeight } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { HarnessLogo } from '../ui/HarnessLogo';
import { Icon } from '../ui/Icon';
import { MessageAttachments } from './attachments/MessageAttachments';
import { useChat } from './chatContext';
import { sentLinkContent, textViewAccessibility, useSentLinkRuns, userBubbleWidth } from '@minicode/ui-native';
import { HostDraftActions } from './HostDraftActions';
import type { UserMessageBlock, UserTurnView } from './turns';
import type { MachineKey } from '../data/machines';
import { AgentReportContext } from './AgentRows';
import { FeedDivider } from './FeedDivider';
import { MessageBubble } from './MessageBubble';
import { AgentSenderLine } from './AgentSenderLine';
import { AgentReports } from './AgentReport';
import { useSlashParts } from './CommandKinds';
import { UITextView } from '@bsky.app/react-native-uitextview';
import { selectableMessage } from './MessageText';
import { pendingAgentStatusLabel, type FeedUserTurn, type PendingAgentStatus } from './agentMessageTurns';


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
    <IncomingAgentMessage
      block={block}
      message={packet?.message ?? { from: actor?.sessionId ?? undefined, to: chat.sessionId, body: block.text }}
      pending={packet?.pending}
      pendingStatus={packet?.status}
    />
  </View>;
  return <View style={styles.group}>
    {block.handoff && <Handoff handoff={block.handoff} />}
    {reports && reports.length > 0 && <AgentReports messages={reports} />}
    <View testID="user-turn-column" style={[styles.turn, incoming ? styles.agentTurn : { maxWidth: userBubbleWidth(block.text) }]}>
    {envelope ? block.agentMessages!.filter(message => !isAgentReport(message)).map((message, index) => <View key={message.deliveryId ?? index} style={styles.message}>
      <AgentSenderLine machineKey={chat.machineKey} from={message.from} to={message.to} automation={message.automation} />
      <UserBubble machineKey={chat.machineKey} block={index === 0 ? block : { text: message.body }} text={message.body} incoming />
    </View>) : <UserBubble machineKey={chat.machineKey} block={block} pending={!!turn.local} />}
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
function IncomingAgentMessage({ block, message, pending, pendingStatus }: {
  block: UserMessageBlock;
  message: Pick<AgentMessage, 'to' | 'body' | 'deliveryId' | 'historical'> & { from?: string };
  pending?: boolean;
  pendingStatus?: PendingAgentStatus;
}) {
  const { machineKey } = useChat();
  const styles = useStyles(makeStyles);
  return <View testID={message.deliveryId ? `agent-message:${message.deliveryId}` : 'agent-message'} style={[styles.agentTurn, { maxWidth: userBubbleWidth(message.body) }]}>
    <View style={styles.senderRow}>
      <AgentSenderLine machineKey={machineKey} from={message.from} to={message.to} historical={message.historical} />
      {pendingStatus && <Text testID="pending-agent-status" style={[styles.pendingStatus, pendingStatus === 'uncertain' && styles.uncertainStatus]}>
        {pendingAgentStatusLabel(pendingStatus)}
      </Text>}
    </View>
    <UserBubble machineKey={machineKey} block={block} text={message.body} incoming pending={pending} />
  </View>;
}

export function UserBubble({ machineKey, block, text = block.text, incoming, pending }: {
  machineKey: MachineKey; block: Pick<UserMessageBlock, 'text' | 'attachments' | 'noteCard'>;
  text?: string; incoming?: boolean; pending?: boolean;
}) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const parts = useSlashParts(readableAutomationText(text));
  const runs = useSentLinkRuns(useMemo(() => parts.map(part => part.kind ? '' : part.text), [parts]));
  const content = parts.map((part, at) => part.kind
    ? <UITextView key={at} style={{ color: theme[part.kind] }}>{part.text}</UITextView>
    : sentLinkContent(runs[at], UITextView, styles.link, theme.link));
  const bubble = text ? <MessageBubble incoming={incoming} pending={pending}>
    <UITextView selectable uiTextView {...textViewAccessibility(content)} style={styles.text}>{content}</UITextView>
  </MessageBubble> : null;
  return <>
    <MessageAttachments machineKey={machineKey} attachments={block.attachments} noteCard={block.noteCard} />
    {bubble && selectableMessage(bubble)}
  </>;
}
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  group: { gap: 6 },
  message: { maxWidth: '100%', alignItems: 'flex-start', gap: 6 },
  turn: { alignSelf: 'flex-end', alignItems: 'flex-end', gap: 6 },
  after: { flexDirection: 'row', alignItems: 'center', gap: 10 },
  pressed: { opacity: OPACITY.pressed },
  agentTurn: { alignSelf: 'flex-start', maxWidth: '86%', alignItems: 'flex-start', gap: 6 },
  senderRow: { flexDirection: 'row', flexWrap: 'wrap', alignItems: 'center', columnGap: 8, rowGap: 2, maxWidth: '100%' },
  pendingStatus: { color: theme.textTertiary, fontSize: font.meta, fontWeight: '500' },
  uncertainStatus: { color: theme.needs },
  text: { color: theme.text, fontSize: font.body, lineHeight: lineHeight.bubble },
  link: { color: theme.link },
  tag: { flexShrink: 1, color: theme.textTertiary, fontSize: font.meta },
});
