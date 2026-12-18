import { Pressable, StyleSheet, Text, View } from 'react-native';
import { agentStatus, type AgentStatusView } from '@minicode/minibot';
import { TaskFace } from '../ui/TaskFace';
import { AgentStatus } from '../ui/AgentStatus';
import { type } from '../theme/type';
import { themed } from '../theme/tokens';

const demoStatus = {
  running: agentStatus({ status: 'running' }),
  need: agentStatus({ needsInput: true }),
  done: agentStatus({ latestTurn: { runId: 'demo', state: 'settled' } }),
};

export function TaskRow({ title, detail, status, statusScope, settled = false, when, tone = 't1', label, onPress, onPressIn, onPressOut }: {
  title: string; detail: string; status: AgentStatusView | keyof typeof demoStatus; when?: string;
  tone?: 't1' | 't2' | 't3' | 't4'; statusScope?: object; settled?: boolean; label?: string; onPress(): void; onPressIn?(): void; onPressOut?(): void;
}) {
  const demo = typeof status === 'string';
  const view = demo ? { ...demoStatus[status], work: { ...demoStatus[status].work, label: detail } } : status;
  return <Pressable accessibilityRole="button" accessibilityLabel={label ?? (demo ? title : `${title}, ${detail}, ${view.work.label}`)} onPress={onPress} onPressIn={onPressIn} onPressOut={onPressOut} style={styles.row}>
    <TaskFace size={38} tone={tone} stateTone={settled ? 'quiet' : view.tone} />
    <View style={styles.text}>
      <Text style={type.label} numberOfLines={1}>{title}</Text>
      <View style={styles.status}>{!demo && <Text style={styles.machine} numberOfLines={1}>{detail} ·</Text>}<AgentStatus view={view} size="line" scope={statusScope} settled={settled} /></View>
    </View>
    {when && <Text style={type.meta}>{when}</Text>}
  </Pressable>;
}
const styles = themed(() => StyleSheet.create({
  row: { minHeight: 60, paddingVertical: 8, paddingHorizontal: 12, borderRadius: 20, flexDirection: 'row', alignItems: 'center', gap: 12 },
  text: { flex: 1, minWidth: 0, gap: 1 },
  status: { flexDirection: 'row', alignItems: 'center', gap: 6, minWidth: 0 },
  machine: { ...type.meta, flexShrink: 1 },
}));
