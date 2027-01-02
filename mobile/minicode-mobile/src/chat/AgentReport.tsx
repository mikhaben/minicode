import { useContext, useState } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import { AGENT_DONE, agentSender, reportStatus, withoutModelSuffix } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import type { AgentMessage } from '@minicode/protocol';
import { useIndexValue, useSessionIndex } from '../data/sessionIndex';
import { font } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';
import { Mascot } from '../ui/Mascot';
import { useChat } from './chatContext';
import { Markdown } from './Markdown';
import { selectableMessage } from './MessageText';
import { MessageBubble } from './MessageBubble';
import { SignatureLine } from './SignatureLine';
import { AgentReportContext } from './AgentRows';
import { FEED_GAP } from './feedSpace';

/** The 13 pt mascot in the approved mobile feed's sender pill (.pill .mascot). */
const SENDER_MASCOT = 13;

/**
 * Reports agents sent this session (D237), one read-only row each on the agents' side, where their
 * rows sit: waiting in its queue (`queued`), or at the head of the turn they started once
 * delivered, unless their sender already has a row in the feed.
 */
export function AgentReports({ messages, queued = false }: { messages: readonly AgentMessage[]; queued?: boolean }) {
  const styles = useStyles(makeStyles);
  return <View testID="agent-reports" style={styles.list}>
    {messages.map((message, index) => <AgentReportRow key={message.deliveryId ?? index} message={message} queued={queued} />)}
  </View>;
}

function AgentReportRow({ message, queued }: { message: AgentMessage; queued: boolean }) {
  const styles = useStyles(makeStyles);
  const { machineKey } = useChat();
  const sender = useIndexValue(useSessionIndex(machineKey), index => index.getSummary(message.from));
  const tombstone = useContext(AgentReportContext)?.tombstones?.get(message.from);
  const [open, setOpen] = useState(false);
  const title = withoutModelSuffix(agentSender({}, sender ?? tombstone ?? undefined, 'another session').name);
  const status = reportStatus(message);
  const shown = status?.label === AGENT_DONE ? undefined : status;
  const label = [`Report from ${title}`, status?.label, queued ? 'queued' : undefined].filter(Boolean).join(', ');
  return <View style={styles.report}>
    <SignatureLine icon={<Mascot mascot={sender?.mascot ?? tombstone?.mascot} size={SENDER_MASCOT} />} name={title}
      label={label} expanded={open} onPress={() => setOpen(!open)} status={(shown || queued) && <>
        {shown && <Text style={[styles.tag, shown.failed && styles.failed]}>{shown.label}</Text>}
        {queued && <Text style={styles.tag}>Queued</Text>}
      </>} />
    {open && <ReportBody message={message} />}
  </View>;
}

export function ReportBody({ message }: { message: AgentMessage }) {
  return selectableMessage(<MessageBubble incoming><Markdown text={message.body} /></MessageBubble>);
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  list: { alignSelf: 'flex-start', maxWidth: '100%', alignItems: 'flex-start', gap: FEED_GAP.related },
  report: { alignItems: 'flex-start', gap: FEED_GAP.label, maxWidth: '100%' },
  tag: { color: theme.textTertiary, fontSize: font.meta },
  failed: { color: theme.failed },
});
