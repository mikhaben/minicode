import { useCallback, useEffect, useState, useSyncExternalStore, type ReactNode } from 'react';
import { ScrollView, StyleSheet, Text, View } from 'react-native';
import { useIsFocused } from '@react-navigation/native';
import type { NativeStackNavigationProp } from '@react-navigation/native-stack';
import { createJobsFeed, type JobsFeed, type JobsFeedState } from '@minicode/client/jobs';
import { formatRelative } from '@minicode/core';
import {
  canDiscardCheckout,
  canStopJob,
  capLogText,
  classifyJob,
  isDiscardingCheckout,
  jobStateLabel,
  localJobOutputNotice,
  machineSlotsSummary,
  remoteChildStateLabel,
} from '@minicode/core/jobs';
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
import { useMinute } from '../features/automations/AutomationRow';
import { font, fontFamily, lineHeight, radius, space } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';
import { Button } from '../ui/Button';
import { useConnectionBanner } from '../ui/ConnectionBanner';
import { EmptyState } from '../ui/EmptyState';
import { ErrorState } from '../ui/ErrorState';
import { Group } from '../ui/Group';
import { LoadingState } from '../ui/LoadingState';
import { Unreachable, useUnreachable } from '../ui/MachineGate';
import { useMachinePicker } from '../ui/MachinePickerLabel';
import { PageHeader, useScreenInsets } from '../ui/PageHeader';
import { Row } from '../ui/Row';

const EMPTY_FEED_STATE: JobsFeedState = { remoteAgents: [], loaded: false };
const LOG_POLL_MS = 2000;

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

function remoteMachineValue(machine: RemoteMachineJobsStatus, now: number): string {
  if (!machine.online) {
    return machine.lastContactAt != null
      ? `Offline · ${formatRelative(machine.lastContactAt, now)}`
      : 'Offline';
  }
  if (machine.slots == null) return 'Connected';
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
  const stateText = isDiscardingCheckout(child)
    ? child.offline
      ? `Discarding · waiting for ${child.machineName}`
      : 'Discarding'
    : child.keptOnRemote
      ? 'Unreturned changes'
      : child.offline
        ? `${remoteChildStateLabel(child.state)} (offline)`
        : remoteChildStateLabel(child.state);
  const parts = [child.machineName, stateText];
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
  return (
    <MachineJobs
      key={machine}
      machine={machine}
      header={header}
      onOpenJob={(jobId) => navigation.push('JobDetail', { machine, jobId })}
    />
  );
}

function MachineJobs({
  machine,
  header,
  onOpenJob,
}: {
  machine: MachineKey;
  header: { onTitle?: () => void; titleLabel?: string; subtitle?: ReactNode };
  onOpenJob: (jobId: string) => void;
}) {
  const styles = useStyles(makeStyles);
  const { top, bottom } = useScreenInsets();
  const unreachable = useUnreachable(machine);
  const now = useMinute();
  const { active, remoteAgents, loaded, error } = useJobsFeed(machine);
  useConnectionBanner(unreachable && active ? [machine] : []);

  const [actionError, setActionError] = useState<string | undefined>();
  const [confirmDiscardId, setConfirmDiscardId] = useState<string | null>(null);
  const [discardingId, setDiscardingId] = useState<string | null>(null);

  async function discardCheckout(child: RemoteAgentLink) {
    setDiscardingId(child.childId);
    setActionError(undefined);
    try {
      const feed = activeFeeds.get(machine)?.feed;
      if (feed) {
        await feed.discardRemoteCheckout(child.childId);
      } else {
        await host.call(
          'remoteAgents.discardCheckout',
          { childId: child.childId },
          { env: machine },
        );
      }
      setConfirmDiscardId(null);
    } catch (failure) {
      setActionError(errorMessage(failure));
    } finally {
      setDiscardingId(null);
    }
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
                  value={remoteMachineValue(remote, now)}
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
                      onPress={() => onOpenJob(job.id)}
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
                      onPress={() => onOpenJob(job.id)}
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
                      onPress={() => onOpenJob(job.id)}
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
                        canDiscardCheckout(child) ? (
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

export function JobDetailScreen({ machine, jobId }: { machine: string; jobId: string }) {
  const styles = useStyles(makeStyles);
  const { top, bottom } = useScreenInsets();
  const isFocused = useIsFocused();
  const unreachable = useUnreachable(machine);
  const { active } = useJobsFeed(machine);
  useConnectionBanner(unreachable && active ? [machine] : []);

  const detailKey = `${machine}:${jobId}`;
  const [fetched, setFetched] = useState<{
    key: string;
    job: Job | null;
    fileWarnings: string[];
    error?: string;
  }>({ key: detailKey, job: null, fileWarnings: [] });
  const [logState, setLogState] = useState<{
    key: string;
    text: string;
    truncated: boolean;
    loaded: boolean;
    error?: string;
  }>({ key: detailKey, text: '', truncated: false, loaded: false });
  const [actionError, setActionError] = useState<string | undefined>();
  const [stopping, setStopping] = useState(false);

  const fetchedJob = fetched.key === detailKey ? fetched.job : null;
  const fileWarnings = fetched.key === detailKey ? fetched.fileWarnings : [];
  const fetchError = fetched.key === detailKey ? fetched.error : undefined;
  const logText = logState.key === detailKey ? logState.text : '';
  const logTruncated = logState.key === detailKey ? logState.truncated : false;
  const logLoaded = logState.key === detailKey ? logState.loaded : false;
  const logError = logState.key === detailKey ? logState.error : undefined;

  const liveJob = active
    ? [...active.running, ...active.queued, ...active.recent].find((job) => job.id === jobId) ??
      null
    : null;
  const job = liveJob ?? fetchedJob;

  useEffect(() => {
    let cancelled = false;
    const feed = activeFeeds.get(machine)?.feed;
    const req = feed ? feed.getJob(jobId) : host.call('jobs.get', { jobId }, { env: machine });
    void req.then(
      (result) => {
        if (cancelled) return;
        setFetched({
          key: detailKey,
          job: result.job,
          fileWarnings: result.fileWarnings ?? [],
        });
      },
      (failure) => {
        if (cancelled) return;
        setFetched({
          key: detailKey,
          job: null,
          fileWarnings: [],
          error: errorMessage(failure),
        });
      },
    );
    return () => {
      cancelled = true;
    };
  }, [detailKey, machine, jobId, liveJob?.status]);

  const jobRole = job?.role;
  const jobStatus = job?.status;

  useEffect(() => {
    if (!isFocused || !jobRole || jobRole === 'local') {
      return;
    }
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const scheduleNext = () => {
      if (cancelled || jobStatus === 'ended') return;
      timer = setTimeout(readOnce, LOG_POLL_MS);
    };
    const readOnce = () => {
      if (cancelled) return;
      const feed = activeFeeds.get(machine)?.feed;
      const req = feed
        ? feed.readLog(jobId, 200)
        : host.call('jobs.log.read', { jobId, tailLines: 200 }, { env: machine });
      void req.then(
        (result) => {
          if (cancelled) return;
          const capped = capLogText(result.text);
          setLogState({
            key: detailKey,
            text: capped.text,
            truncated: capped.truncated || result.truncated || result.droppedBefore > 0,
            loaded: true,
          });
          scheduleNext();
        },
        (failure) => {
          if (cancelled) return;
          setLogState({
            key: detailKey,
            text: '',
            truncated: false,
            loaded: true,
            error: errorMessage(failure),
          });
          scheduleNext();
        },
      );
    };
    readOnce();
    return () => {
      cancelled = true;
      if (timer !== undefined) clearTimeout(timer);
    };
  }, [detailKey, isFocused, machine, jobId, jobRole, jobStatus]);

  async function stopThisJob(target: Job) {
    setStopping(true);
    setActionError(undefined);
    try {
      const feed = activeFeeds.get(machine)?.feed;
      const res = feed
        ? await feed.stopJob(target.id)
        : await host.call('jobs.stop', { jobId: target.id }, { env: machine });
      setFetched((prev) => ({
        key: detailKey,
        job: res.job,
        fileWarnings: prev.key === detailKey ? prev.fileWarnings : [],
      }));
    } catch (failure) {
      setActionError(errorMessage(failure));
    } finally {
      setStopping(false);
    }
  }

  if (!job) {
    return (
      <View style={styles.page}>
        <ScrollView
          contentContainerStyle={[
            styles.content,
            styles.still,
            { paddingTop: top, paddingBottom: bottom },
          ]}
        >
          {fetchError ? (
            <ErrorState context="machine" error={fetchError} />
          ) : (
            <LoadingState label="Loading job" />
          )}
        </ScrollView>
        <PageHeader title="Job" />
      </View>
    );
  }

  const classified = classifyJob(job, isJobMachineOffline(job, active));
  const stateLabel = jobStateLabel(classified);
  const outcomeReason =
    classified.kind === 'not_started' || classified.kind === 'lost' ? classified.message : null;
  const localNotice = localJobOutputNotice(job);
  const stoppable = canStopJob(job);
  const stopDisabled = Boolean(job.stopRequested) || stopping;

  return (
    <View style={styles.page}>
      <ScrollView
        contentContainerStyle={[styles.content, { paddingTop: top, paddingBottom: bottom }]}
      >
        <Group first>
          <Row title="Status" value={stateLabel} />
          <Row title="Machine" value={job.machineName ?? 'This machine'} />
          {job.commitSha ? <Row title="Commit" value={job.commitSha.slice(0, 12)} /> : null}
          {job.sessionId ? <Row title="Session" value={job.sessionId} /> : null}
          {job.filesCount ? <Row title="Files" value={String(job.filesCount)} /> : null}
        </Group>

        {outcomeReason ? (
          <View style={styles.gap}>
            <Group label="Reason">
              <Row title={outcomeReason} wrap />
            </Group>
          </View>
        ) : null}

        {fileWarnings.length > 0 ? (
          <View style={styles.gap}>
            <Group label="File warnings">
              {fileWarnings.map((warning, index) => (
                <Row key={`${index}-${warning}`} title={warning} wrap />
              ))}
            </Group>
          </View>
        ) : null}

        {stoppable ? (
          <View style={styles.actions}>
            <Button
              variant="danger"
              label="Stop"
              disabled={stopDisabled}
              loading={stopping}
              onPress={() => {
                void stopThisJob(job);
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
          ) : !logLoaded ? (
            <LoadingState inline label="Loading job log" />
          ) : logError ? (
            <ErrorState inline context="machine" error={logError} />
          ) : (
            <View style={styles.logCard}>
              {logTruncated ? <Text style={styles.logMeta}>Showing latest log tail</Text> : null}
              <Text selectable testID="job-log-output" style={styles.logText}>
                {logText.length > 0 ? logText : 'No output yet.'}
              </Text>
            </View>
          )}
        </View>
      </ScrollView>
      <PageHeader title={job.title} />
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
