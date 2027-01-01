import { View } from 'react-native';
import { classifyJob, jobStateLabel, type JobDisplayState } from '@minicode/core/jobs';
import type { SessionRowStatus } from '@minicode/core';
import { SheetRow } from '../chat/SheetRow';
import { useSessionJobs } from '../data/jobs';
import type { MachineKey } from '../data/machines';
import type { SheetContentProps } from './sheetContext';

export type JobsSheetProps = {
  machineKey: MachineKey; sessionId: string;
  onOpenJob: (machine: MachineKey, jobId: string) => void;
};

const INDICATOR: Record<JobDisplayState['kind'], SessionRowStatus> = {
  running: 'working', sending_source: 'working', stop_pending: 'working',
  waiting: 'idle', passed: 'idle', stopped: 'idle',
  failed: 'failed', signaled: 'failed', not_started: 'failed', lost: 'failed', machine_offline: 'failed',
};

export function JobsSheet({ machineKey, sessionId, onOpenJob }: SheetContentProps<'jobs'>) {
  const jobs = useSessionJobs(machineKey, sessionId);
  return <View testID="jobs-sheet">
    {jobs.map(({ machine, job, agent, offline }) => {
      const state = classifyJob(job, offline);
      return <SheetRow key={`${machine}\n${job.id}`} title={job.title} tag={agent} indicator={INDICATOR[state.kind]} shown={jobStateLabel(state)}
        onPress={() => onOpenJob(machine, job.id)} />;
    })}
  </View>;
}
