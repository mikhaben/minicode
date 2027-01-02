import { View } from 'react-native';
import { useSessionJobs } from '../data/jobs';
import type { MachineKey } from '../data/machines';
import { JobRows } from '../features/jobs/JobRows';
import { SheetHeader } from './SheetHeader';
import type { SheetContentProps } from './sheetContext';

export type JobsSheetProps = {
  machineKey: MachineKey; sessionId: string;
  onOpenJob: (machine: MachineKey, jobId: string) => void;
};

export function JobsSheet({ machineKey, sessionId, onOpenJob }: SheetContentProps<'jobs'>) {
  return <View testID="jobs-sheet">
    <SheetHeader title="Jobs" />
    <JobRows jobs={useSessionJobs(machineKey, sessionId)} onOpenJob={onOpenJob} />
  </View>;
}
