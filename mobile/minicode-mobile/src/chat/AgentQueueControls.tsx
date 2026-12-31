import { Pressable, StyleSheet, Text, View } from 'react-native';
import { OPACITY, type ThemeTokens } from '@minicode/theme';
import { useClient } from '../app/ClientContext';
import { retained } from '../app/types';
import { operationKey } from '../data/commands';
import { useMachineOpen } from '../data/machines';
import { useSessionSelector, type SessionState } from '../data/sessionStore';
import { font } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';
import type { AgentQueueControl, AgentTalkHeading } from './agentMessageTurns';
import { useChat } from './chatContext';
import { QueuePaused } from './QueueStrip';


const isReady = (state: SessionState) => state.kind === 'ready';
const isArchived = (state: SessionState) => !!retained(state)?.archived;
const hasUncertain = (state: SessionState) => !!retained(state)?.session.uncertainQueueIds?.length;

export function AgentDiscard({ ids, count }: AgentQueueControl) {
  const styles = useStyles(makeStyles);
  const { machineKey, sessionId } = useChat();
  const { client } = useClient();
  const online = useMachineOpen(machineKey);
  const label = count > 1 ? `Discard all ${count}` : 'Discard';
  const discard = () => {
    for (const id of ids) void client.execute(operationKey(machineKey, `queue.remove:${sessionId}:${id}`), 'sessions.queue.remove', { sessionId, queueId: id }, { machine: machineKey });
  };
  return <Pressable accessibilityRole="button" accessibilityLabel={label} accessibilityState={{ disabled: !online }} disabled={!online} hitSlop={8} onPress={discard}>
    <Text style={[styles.action, !online && styles.disabled]}>{label}</Text>
  </Pressable>;
}

export function AgentQueueHeading({ heading }: { heading: AgentTalkHeading }) {
  const styles = useStyles(makeStyles);
  const { machineKey, sessionId } = useChat();
  const online = useMachineOpen(machineKey);
  const ready = useSessionSelector(machineKey, sessionId, isReady);
  const archived = useSessionSelector(machineKey, sessionId, isArchived);
  const uncertain = useSessionSelector(machineKey, sessionId, hasUncertain);
  return <View testID="agent-queue-heading" style={styles.heading}>
    {heading.paused ? <QueuePaused disabled={!online || !ready} resumable={!archived} uncertain={uncertain} /> : <Text style={styles.label}>Not read yet</Text>}
    {heading.discard && <AgentDiscard {...heading.discard} />}
  </View>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  heading: { flexDirection: 'row', flexWrap: 'wrap', alignItems: 'center', columnGap: 12, rowGap: 2 },
  label: { color: theme.textTertiary, fontSize: font.meta },
  action: { color: theme.text, fontSize: font.meta, fontWeight: '600' },
  disabled: { opacity: OPACITY.disabled },
});
