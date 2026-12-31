import { useState } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { hasMoreLines, isAgentReport, readableAutomationText, reportStatus, talkPreview, talkTone, withoutDoneStatus } from '@minicode/core';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import { userBubbleWidth } from '@minicode/ui-native';
import { font, lineHeight } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Icon } from '../ui/Icon';
import { AgentDiscard, AgentQueueHeading } from './AgentQueueControls';
import { AgentSenderLine } from './AgentSenderLine';
import { MessageAttachments } from './attachments/MessageAttachments';
import { useChat } from './chatContext';
import { Markdown } from './Markdown';
import { MessageBubble } from './MessageBubble';
import { selectableMessage } from './MessageText';
import { MessageWords } from './UserBubble';
import { pendingAgentStatusLabel, type AgentTalkMessage, type AgentTalkPacket, type AgentTalkPart } from './agentMessageTurns';


const TASK_LINES = 4;
const MEASURED_CHARS = 1200;
const TONE_ICON = 14;

function statusOf({ kind = 'message', ...message }: AgentTalkMessage) {
  return reportStatus({ kind, ...message });
}

function bodyOf({ message }: AgentTalkPart): string {
  return withoutDoneStatus(message.body) || message.body.trim();
}

function briefOf({ message }: AgentTalkPart, joined: boolean): { text: string; lines: number; more: boolean } {
  if (message.kind === 'task' && !joined) return { text: readableAutomationText(message.body.trim()), lines: TASK_LINES, more: false };
  const body = readableAutomationText(withoutDoneStatus(message.body));
  return { text: talkPreview(body) || statusOf(message)?.label || talkPreview(message.body), lines: 1, more: joined || hasMoreLines(body) || body.includes('](') };
}

export function AgentTalk({ packet }: { packet: AgentTalkPacket }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const { machineKey } = useChat();
  const [open, setOpen] = useState(false);
  const [showsEarlier, setShowsEarlier] = useState(false);
  const { talks, pending, status, discard, heading } = packet;
  const newest = talks.at(-1)!;
  const { message } = newest;
  const id = talks[0]!.message.deliveryId;
  const uncertain = status === 'uncertain';
  const tone = talkTone(message);
  const report = statusOf(message);
  const ended = uncertain ? undefined : tone === 'failed' || tone === 'stopped' ? report : undefined;
  const icon = uncertain ? <Icon name="alert" size={TONE_ICON} color={theme.needs} />
    : tone === 'failed' ? <Icon name="alert" size={TONE_ICON} color={theme.failed} />
    : tone === 'done' ? <Icon name="tick" size={TONE_ICON} color={theme.done} /> : undefined;
  const shown = open && showsEarlier ? talks : [newest];
  const waits = status && pendingAgentStatusLabel(status);
  return <View testID={id ? `agent-message:${id}` : 'agent-message'} style={[styles.talk, { maxWidth: open ? userBubbleWidth(message.body) : '85%' }]}>
    {heading && <AgentQueueHeading heading={heading} />}
    <View style={styles.head}>
      <AgentSenderLine machineKey={machineKey} from={message.from} to={message.to} historical={message.historical} icon={icon} outcome={tone === 'message' ? undefined : report?.label} waits={waits} />
      {uncertain && <Text testID="pending-agent-status" style={[styles.status, styles.uncertain]}>{waits}</Text>}
      {ended && <Text style={[styles.status, ended.failed && styles.failed]}>{ended.label}</Text>}
      {talks.length > 1 && <Text style={styles.status}>{`${talks.length} updates`}</Text>}
      {discard && <AgentDiscard {...discard} />}
    </View>
    {shown.map((talk, at) => <MessageAttachments key={talk.message.deliveryId ?? at} machineKey={machineKey} attachments={talk.block.attachments} noteCard={talk.block.noteCard} />)}
    {open ? selectableMessage(<MessageBubble incoming pending={pending}>
      {talks.length > 1 && !showsEarlier && <Quiet label={`${talks.length - 1} earlier`} onPress={() => setShowsEarlier(true)} />}
      {shown.map((talk, at) => <View key={talk.message.deliveryId ?? at} style={at > 0 && styles.later}><TalkBody talk={talk} /></View>)}
      <Quiet label="less" accessibilityLabel="Show less" onPress={() => setOpen(false)} />
    </MessageBubble>) : <TalkBrief key={message.deliveryId} talk={newest} joined={talks.length > 1} pending={pending} onOpen={() => setOpen(true)} />}
  </View>;
}

function TalkBody({ talk }: { talk: AgentTalkPart }) {
  const { message } = talk;
  return message.kind && isAgentReport({ kind: message.kind }) && !message.coordination ? <Markdown text={bodyOf(talk)} /> : <MessageWords text={bodyOf(talk)} />;
}

function TalkBrief({ talk, joined, pending, onOpen }: { talk: AgentTalkPart; joined: boolean; pending: boolean; onOpen: () => void }) {
  const styles = useStyles(makeStyles);
  const [clipped, setClipped] = useState<boolean>();
  const brief = briefOf(talk, joined);
  if (!brief.text) return null;
  const more = brief.more || !!clipped;
  const text = brief.text.slice(0, MEASURED_CHARS);
  const bubble = <MessageBubble incoming pending={pending}>
    <View style={[styles.brief, brief.lines > 1 && styles.stacked]}>
      <View style={styles.words}>
        {!more && clipped === false ? <MessageWords text={text} /> : <Text numberOfLines={brief.lines} style={styles.text}>{text}</Text>}
        <Text accessibilityElementsHidden importantForAccessibility="no-hide-descendants" testID="agent-brief-measure" style={[styles.text, styles.measure]}
          onTextLayout={event => setClipped(event.nativeEvent.lines.length > brief.lines)}>{text}</Text>
      </View>
      {more && <Text style={styles.more}>more</Text>}
    </View>
  </MessageBubble>;
  if (!more) return selectableMessage(bubble);
  return <Pressable accessibilityRole="button" accessibilityLabel={text} accessibilityHint="Shows the full message" accessibilityState={{ expanded: false }}
    onPress={onOpen} style={({ pressed }) => pressed && styles.pressed}>{bubble}</Pressable>;
}

function Quiet({ label, accessibilityLabel = label, onPress }: { label: string; accessibilityLabel?: string; onPress: () => void }) {
  const styles = useStyles(makeStyles);
  return <Pressable accessibilityRole="button" accessibilityLabel={accessibilityLabel} hitSlop={8} onPress={onPress} style={({ pressed }) => [styles.quiet, pressed && styles.pressed]}>
    <Text style={styles.more}>{label}</Text>
  </Pressable>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  talk: { alignSelf: 'flex-start', alignItems: 'flex-start', gap: 6 },
  head: { flexDirection: 'row', flexWrap: 'wrap', alignItems: 'center', columnGap: 8, rowGap: 2, maxWidth: '100%' },
  status: { color: theme.textTertiary, fontSize: font.meta, fontWeight: '500' },
  uncertain: { color: theme.needs },
  failed: { color: theme.failed },
  brief: { flexDirection: 'row', alignItems: 'baseline', gap: 8 },
  stacked: { flexDirection: 'column', alignItems: 'flex-start', gap: 2 },
  words: { flexShrink: 1, minWidth: 0 },
  text: { color: theme.text, fontSize: font.body, lineHeight: lineHeight.bubble },
  measure: { position: 'absolute', left: 0, right: 0, opacity: 0 },
  more: { color: theme.textTertiary, fontSize: font.meta, lineHeight: lineHeight.bubble },
  later: { marginTop: 9, paddingTop: 9, borderTopWidth: StyleSheet.hairlineWidth, borderTopColor: theme.strokeControl },
  quiet: { alignSelf: 'flex-start' },
  pressed: { opacity: OPACITY.pressed },
});
