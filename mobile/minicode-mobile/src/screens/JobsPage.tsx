import { useCallback, useEffect, useState, useSyncExternalStore, type ReactNode } from 'react';
import { ScrollView, StyleSheet, Text, View } from 'react-native';
import type { NativeStackNavigationProp } from '@react-navigation/native-stack';
import { createJobsFeed, type JobsFeed, type JobsFeedState } from '@minicode/client';
import {
  canStopJob,
  capLogText,
  classifyJob,
  jobStateLabel,
  localJobOutputNotice,
  machineSlotsSummary,
} from '@minicode/core';
import { host } from '@minicode/host';
import type {
  Job,
  JobBatteryState,
  JobsActiveState,
  RemoteAgentLink,
  RemoteMachineJobsStatus,
} from '@minicode/protocol';
import type { ThemeTokens } from '@minicode/theme';
import { machineSubscribe } from '../app/hostRuntime';
import { errorMessage, type Routes } from '../app/types';
import type { MachineKey } from '../data/machines';
import { font, fontFamily, lineHeight, radius, space } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';
import { Button } from '../ui/Button';
import { EmptyState } from '../ui/EmptyState';
import { ErrorState } from '../ui/ErrorState';
import { Group } from '../ui/Group';
import { LoadingState } from '../ui/LoadingState';
import { Unreachable, useUnreachable } from '../ui/MachineGate';
import { useMachinePicker } from '../ui/MachinePickerLabel';
import { HeaderButton, PageHeader, useScreenInsets } from '../ui/PageHeader';
import { Row } from '../ui/Row';

const EMPTY_FEED_STATE: JobsFeedState = { remoteAgents: [], loaded: false };

type ActiveFeed = {
  feed: JobsFeed;
  refs: number;
};

const activeFeeds = new Map<MachineKey, ActiveFeed>();

function acquireFeed(machine: MachineKey): JobsFeed {
  const existing = activeFeeds.get(machine);
  if (existing) return existing.feed;
  const created = createJobsFeed(host, { subscribe: machineSubscribe }, machine);
  activeFeeds.set(machine, { feed: created, refs: 0 });
  return created;
}

function subscribeJobs(machine: MachineKey, listener: () => void): () => void {
  acquireFeed(machine);
  const entry = activeFeeds.get(machine)!;
  entry.refs += 1;
  const off = entry.feed.subscribe(listener);
  return () => {
    off();
    entry.refs -= 1;
    if (entry.refs <= 0 && activeFeeds.get(machine) === entry) {
      entry.feed.dispose();
      activeFeeds.delete(machine);
    }
  };
}

function readJobs(machine: MachineKey): JobsFeedState {
  return activeFeeds.get(machine)?.feed.getSnapshot() ?? EMPTY_FEED_STATE;
}

function useJobsFeed(machine: MachineKey): JobsFeedState {
  return useSyncExternalStore(
    useCallback((listener) => subscribeJobs(machine, listener), [machine]),
    () => readJobs(machine),
  );
}

function batteryLabel(battery: JobBatteryState | undefined): string | undefined {
  if (!battery || battery.kind === 'none') return undefined;
  if (battery.kind === 'unknown') return 'Unknown';
  return battery.charging ? `${battery.percent}% charging` : `${battery.percent}%`;
}

function isJobMachineOffline(job: Job, active: JobsActiveState | undefined): boolean {
  if (job.role !== 'origin' || !job.machineId) return false;
  const remote = active?.remoteMachines?.find((m) => m.environmentId === job.machineId);
  return remote ? !remote.online : false;
}

function remoteMachineValue(machine: RemoteMachineJobsStatus): string {
  if (!machine.online) return 'Offline';
  const parts = [`${machine.running}/${machine.slots} slots`];
  if (machine.queued > 0) parts.push(`${machine.queued} queued`);
  if (machine.paused) parts.push('paused');
  return parts.join(' · ');
}

function jobSubtitle(job: Job, active: JobsActiveState | undefined): string {
  const state = jobStateLabel(classifyJob(job, isJobMachineOffline(job, active)));
  if (job.role === 'origin' && job.machineName) {
    return `${job.machineName} · ${state}`;
  }
  return state;
}

function remoteChildSubtitle(child: RemoteAgentLink): string {
  const parts = [child.machineName, child.offline ? `${child.state} (offline)` : child.state];
  if (child.returnBranch) parts.push(child.returnBranch);
  return parts.join(' · ');
}

export function JobsPage({
  machine: routeMachine,
  navigation,
}: {
  machine?: string;
  navigation: NativeStackNavigationProp<Routes>;
}) {
  const routePicker = routeMachine
    ? {
        machine: routeMachine,
        pick: (next: MachineKey) => navigation.setParams({ machine: next }),
      }
    : undefined;
  const { machine, header } = useMachinePicker('Jobs', routePicker);
  const styles = useStyles(makeStyles);
  if (machine === undefined) {
    return (
      <View style={styles.page}>
        <EmptyState testID="empty-no-machine" icon="terminal" title="No machine paired" />
        <PageHeader title="Jobs" />
      </View>
    );
  }
  return <MachineJobs key={machine} machine={machine} header={header} />;
}

function MachineJobs({
  machine,
  header,
}: {
  machine: MachineKey;
  header: { onTitle?: () => void; titleLabel?: string; subtitle?: ReactNode };
}) {
  const styles = useStyles(makeStyles);
  const { top, bottom } = useScreenInsets();
  const unreachable = useUnreachable(machine);
  const { active, remoteAgents, loaded, error } = useJobsFeed(machine);
  const [selectedJobId, setSelectedJobId] = useState<string | null>(null);
  const [logText, setLogText] = useState<string>('');
  const [logTruncated, setLogTruncated] = useState(false);
  const [logLoading, setLogLoading] = useState(false);
  const [logError, setLogError] = useState<string | undefined>();
  const [actionError, setActionError] = useState<string | undefined>();
  const [stoppingId, setStoppingId] = useState<string | null>(null);
  const [confirmDiscardId, setConfirmDiscardId] = useState<string | null>(null);
  const [discardingId, setDiscardingId] = useState<string | null>(null);

  const allJobs: readonly Job[] = active
    ? [...active.running, ...active.queued, ...active.recent]
    : [];
  const selectedJob = selectedJobId
    ? allJobs.find((job) => job.id === selectedJobId) ?? null
    : null;

  useEffect(() => {
    if (!selectedJob || selectedJob.role === 'local') {
      return;
    }
    let cancelled = false;
    const jobId = selectedJob.id;
    const feed = activeFeeds.get(machine)?.feed;
    const load = feed
      ? feed.readLog(jobId, 200)
      : host.call('jobs.log.read', { jobId, tailLines: 200 }, { env: machine });
    void load.then(
      (result) => {
        if (cancelled) return;
        const capped = capLogText(result.text);
        setLogText(capped.text);
        setLogTruncated(capped.truncated || result.truncated || result.droppedBefore > 0);
        setLogError(undefined);
        setLogLoading(false);
      },
      (failure) => {
        if (cancelled) return;
        setLogError(errorMessage(failure));
        setLogLoading(false);
      },
    );
    return () => {
      cancelled = true;
    };
  }, [machine, selectedJob?.id, selectedJob?.role, selectedJob?.updatedAt]);

  function openJob(job: Job) {
    setSelectedJobId(job.id);
    setActionError(undefined);
    setLogError(undefined);
    if (job.role === 'local') {
      setLogText('');
      setLogTruncated(false);
      setLogLoading(false);
    } else {
      setLogText('');
      setLogTruncated(false);
      setLogLoading(true);
    }
  }

  async function stopSelectedJob(job: Job) {
    setStoppingId(job.id);
    setActionError(undefined);
    try {
      const feed = activeFeeds.get(machine)?.feed;
      if (feed) {
        await feed.stopJob(job.id);
      } else {
        await host.call('jobs.stop', { jobId: job.id }, { env: machine });
      }
    } catch (failure) {
      setActionError(errorMessage(failure));
    } finally {
      setStoppingId(null);
    }
  }

  async function discardCheckout(child: RemoteAgentLink) {
    setDiscardingId(child.childId);
    setActionError(undefined);
    try {
      const feed = activeFeeds.get(machine)?.feed;
      if (feed) {
        await feed.discardRemoteCheckout(child.childId);
      } else {
        await host.call('remoteAgents.discardCheckout', { childId: child.childId }, { env: machine });
      }
      setConfirmDiscardId(null);
    } catch (failure) {
      setActionError(errorMessage(failure));
    } finally {
      setDiscardingId(null);
    }
  }

  if (selectedJob) {
    const stateLabel = jobStateLabel(
      classifyJob(selectedJob, isJobMachineOffline(selectedJob, active)),
    );
    const localNotice = localJobOutputNotice(selectedJob);
    const stoppable = canStopJob(selectedJob);
    return (
      <View style={styles.page}>
        <ScrollView
          contentContainerStyle={[styles.content, { paddingTop: top, paddingBottom: bottom }]}
        >
          <Group first>
            <Row title="Status" value={stateLabel} />
            <Row
              title="Machine"
              value={selectedJob.machineName ?? 'This machine'}
            />
            {selectedJob.commitSha ? (
              <Row title="Commit" value={selectedJob.commitSha.slice(0, 12)} />
            ) : null}
            {selectedJob.sessionId ? (
              <Row title="Session" value={selectedJob.sessionId} />
            ) : null}
            {selectedJob.filesCount ? (
              <Row title="Files" value={String(selectedJob.filesCount)} />
            ) : null}
          </Group>

          {stoppable ? (
            <View style={styles.actions}>
              <Button
                variant="danger"
                label="Stop"
                loading={stoppingId === selectedJob.id}
                onPress={() => {
                  void stopSelectedJob(selectedJob);
                }}
              />
            </View>
          ) : null}

          {actionError ? (
            <Text selectable accessibilityRole="alert" style={styles.errorText}>
              {actionError}
            </Text>
          ) : null}

          <View style={styles.gap}>
            {localNotice ? (
              <Group label="Output">
                <Row title={localNotice} wrap />
              </Group>
            ) : logLoading ? (
              <LoadingState inline label="Loading job log" />
            ) : logError ? (
              <ErrorState inline context="machine" error={logError} />
            ) : (
              <View style={styles.logCard}>
                {logTruncated ? (
                  <Text style={styles.logMeta}>Showing latest log tail</Text>
                ) : null}
                <Text selectable testID="job-log-output" style={styles.logText}>
                  {logText.length > 0 ? logText : 'No output yet.'}
                </Text>
              </View>
            )}
          </View>
        </ScrollView>
        <PageHeader
          title={selectedJob.title}
          trailing={
            <HeaderButton
              icon="cancel"
              label="Close job detail"
              onPress={() => setSelectedJobId(null)}
            />
          }
        />
      </View>
    );
  }

  const battery = batteryLabel(active?.battery);
  const running = active?.running ?? [];
  const queued = active?.queued ?? [];
  const recent = active?.recent ?? [];
  const empty =
    running.length === 0 &&
    queued.length === 0 &&
    recent.length === 0 &&
    remoteAgents.length === 0;

  return (
    <View style={styles.page}>
      <ScrollView
        contentContainerStyle={[
          styles.content,
          empty && styles.still,
          { paddingTop: top, paddingBottom: bottom },
        ]}
      >
        {!active && unreachable ? (
          <Unreachable
            machineKey={machine}
            machineName={unreachable.name}
            state={unreachable.state}
          />
        ) : !active && error ? (
          <ErrorState context="machine" error={error} />
        ) : !loaded || !active ? (
          <LoadingState label="Loading jobs" />
        ) : (
          <>
            <Group first label="Machine">
              <Row title="Slots" value={machineSlotsSummary(active)} />
              {battery ? <Row title="Battery" value={battery} /> : null}
              {(active.remoteMachines ?? []).map((remote) => (
                <Row
                  key={remote.environmentId}
                  icon="laptop"
                  title={remote.name}
                  value={remoteMachineValue(remote)}
                />
              ))}
            </Group>

            {actionError ? (
              <Text selectable accessibilityRole="alert" style={styles.errorText}>
                {actionError}
              </Text>
            ) : null}

            {running.length > 0 ? (
              <View style={styles.gap}>
                <Group label="Running">
                  {running.map((job) => (
                    <Row
                      key={job.id}
                      icon="terminal"
                      title={job.title}
                      subtitle={jobSubtitle(job, active)}
                      chevron
                      onPress={() => openJob(job)}
                    />
                  ))}
                </Group>
              </View>
            ) : null}

            {queued.length > 0 ? (
              <View style={styles.gap}>
                <Group label="Queued">
                  {queued.map((job) => (
                    <Row
                      key={job.id}
                      icon="clock"
                      title={job.title}
                      subtitle={jobSubtitle(job, active)}
                      chevron
                      onPress={() => openJob(job)}
                    />
                  ))}
                </Group>
              </View>
            ) : null}

            {recent.length > 0 ? (
              <View style={styles.gap}>
                <Group label="Recent">
                  {recent.map((job) => (
                    <Row
                      key={job.id}
                      icon="terminal"
                      title={job.title}
                      subtitle={jobSubtitle(job, active)}
                      chevron
                      onPress={() => openJob(job)}
                    />
                  ))}
                </Group>
              </View>
            ) : null}

            {remoteAgents.length > 0 ? (
              <View style={styles.gap}>
                <Group label="Remote agents">
                  {remoteAgents.map((child) => (
                    <Row
                      key={child.childId}
                      icon="laptop"
                      title={child.title}
                      subtitle={remoteChildSubtitle(child)}
                      wrap
                      footer={
                        child.keptOnRemote ? (
                          <View style={styles.discardRow}>
                            {confirmDiscardId === child.childId ? (
                              <>
                                <Button
                                  small
                                  variant="danger"
                                  label={`Confirm discard on ${child.machineName}`}
                                  loading={discardingId === child.childId}
                                  onPress={() => {
                                    void discardCheckout(child);
                                  }}
                                />
                                <Button
                                  small
                                  label="Cancel"
                                  onPress={() => setConfirmDiscardId(null)}
                                />
                              </>
                            ) : (
                              <Button
                                small
                                variant="danger"
                                label={`Discard changes on ${child.machineName}`}
                                onPress={() => setConfirmDiscardId(child.childId)}
                              />
                            )}
                          </View>
                        ) : undefined
                      }
                    />
                  ))}
                </Group>
              </View>
            ) : null}

            {empty ? (
              <EmptyState inline testID="empty-jobs" icon="terminal" title="No jobs" />
            ) : null}
          </>
        )}
      </ScrollView>
      <PageHeader title="Jobs" {...header} />
    </View>
  );
}

const makeStyles = (theme: ThemeTokens) =>
  StyleSheet.create({
    page: { flex: 1 },
    content: { paddingHorizontal: 14 },
    still: { flexGrow: 1 },
    gap: { marginTop: 14 },
    actions: { marginTop: 14 },
    discardRow: { flexDirection: 'row', flexWrap: 'wrap', gap: 8, marginTop: 8 },
    errorText: {
      color: theme.failed,
      fontSize: font.meta,
      lineHeight: lineHeight.meta,
      marginHorizontal: 10,
      marginTop: space.md,
    },
    logCard: {
      borderRadius: radius.lg,
      backgroundColor: theme.fillSubtle,
      padding: 12,
      gap: 8,
    },
    logMeta: {
      color: theme.textTertiary,
      fontSize: font.meta,
    },
    logText: {
      color: theme.text,
      fontFamily: fontFamily.mono,
      fontSize: font.code,
      lineHeight: lineHeight.meta,
    },
  });
