import { Pressable, StyleSheet, Text, View } from 'react-native';
import { classifyJob, jobStateLabel, type JobDisplayState } from '@minicode/core/jobs';
import type { ThemeTokens } from '@minicode/theme';
import type { MachineJob } from '../../data/jobs';
import type { MachineKey } from '../../data/machines';
import { useStyles, useTheme } from '../../theme/ThemeProvider';
import { font, radius, size, space } from '../../theme/type';
import { SESSION_ROW_PADDING } from '../home/RowBody';

const DOT: Record<JobDisplayState['kind'], 'working' | 'done' | 'failed' | 'textTertiary'> = {
  running: 'working', sending_source: 'working', stop_pending: 'working', passed: 'done',
  waiting: 'textTertiary', stopped: 'textTertiary', machine_offline: 'textTertiary',
  failed: 'failed', signaled: 'failed', not_started: 'failed', lost: 'failed',
};

const groupOf = ({ job }: MachineJob) => job.status === 'queued' || job.status === 'ended' ? job.status : 'working';

export function JobRows({ jobs, onOpenJob }: { jobs: readonly MachineJob[]; onOpenJob: (machine: MachineKey, jobId: string) => void }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  return jobs.map((row, index) => {
    const { machine, job, agent, offline } = row;
    const startsGroup = index > 0 && groupOf(row) !== groupOf(jobs[index - 1]!);
    const state = classifyJob(job, offline);
    const detail = agent ?? (job.role === 'origin' ? job.machineName : undefined);
    return <Pressable key={`${machine}\n${job.id}`} accessibilityRole="button" accessibilityLabel={[job.title, detail, jobStateLabel(state)].filter(Boolean).join(', ')}
      onPress={() => onOpenJob(machine, job.id)} style={({ pressed }) => [styles.row, startsGroup && styles.group, pressed && styles.pressed]}>
      <Text numberOfLines={1} style={styles.title}>{job.title}</Text>
      {detail && <Text numberOfLines={1} style={styles.detail}>{detail}</Text>}
      {state.kind === 'waiting' && state.position != null ? <Text style={styles.place}>{`#${state.position}`}</Text>
        : <View testID={`job-dot-${job.id}`} style={[styles.dot, { backgroundColor: theme[DOT[state.kind]] }]} />}
    </Pressable>;
  });
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  row: { marginTop: 2, borderRadius: radius.md, flexDirection: 'row', alignItems: 'center', gap: space.sm, paddingVertical: SESSION_ROW_PADDING, paddingHorizontal: 12 },
  group: { marginTop: space.lg },
  pressed: { backgroundColor: theme.surfacePress },
  title: { flexShrink: 1, color: theme.text, fontSize: font.rowTitleSmall, fontWeight: '500' },
  detail: { flexShrink: 1000, color: theme.textTertiary, fontSize: font.meta },
  place: { flexShrink: 0, marginLeft: 'auto', color: theme.textTertiary, fontSize: font.meta, fontVariant: ['tabular-nums'] },
  dot: { flexShrink: 0, marginLeft: 'auto', width: size.dot, height: size.dot, borderRadius: size.dot / 2 },
});
