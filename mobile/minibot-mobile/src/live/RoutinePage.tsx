import { useEffect, useState } from 'react';
import * as Clipboard from 'expo-clipboard';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { useStoreSelector } from '@minicode/client/react';
import { automationCheckoutLabel, automationRunFallbackLine, automationRunPlace, automationStatusFacts, automationStatusLook, clockTimesIn, draftFromAutomation, formatAutomationRunAt, projectName, RUNTIME_MODE_LABEL, UNATTENDED_FULL_ACCESS, viewRun, watchAutomations, withAgentRequest, type Automation, type AutomationDraft, type AutomationRun, type ClockFormat } from '@minicode/core';
import { effortChoice, effortSetting, routineChangeRequest, routineConditions, routineUpsert, rowModel } from '@minicode/minibot';
import { useClock } from '@minicode/ui-native';
import { Group, Row, Toggle } from '../settings/controls';
import { Button } from '../ui/Button';
import { Icon } from '../ui/Icon';
import { RowsSkeleton } from '../ui/Skeleton';
import { StatePanel } from '../ui/StatePanel';
import { liveModals, type HomeRef } from '../modals/modals';
import { colors, themed } from '../theme/tokens';
import { type } from '../theme/type';
import { useMachineAgents, type MachineAgents } from './agent';
import { CommandStatus } from './Requests';
import { useLiveNavigation, useRuntime } from './runtime';
import { useBotName, useMini } from './Chrome';

type Runtime = ReturnType<typeof useRuntime>;
const COPIED_MS = 1500;
function CopyId({ id }: { id: string }) {
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    if (!copied) return;
    const timer = setTimeout(() => setCopied(false), COPIED_MS);
    return () => clearTimeout(timer);
  }, [copied]);
  return <Row title="ID" sub={id} end={<Pressable hitSlop={8} accessibilityRole="button" accessibilityLabel={copied ? 'Copied' : 'Copy routine ID'} onPress={() => { void Clipboard.setStringAsync(id).then(done => { if (done) setCopied(true); }); }}><Icon name={copied ? 'check' : 'copy'} size={16} color={colors.ink3} /></Pressable>} />;
}
const message = (error: unknown) => error instanceof Error ? error.message : String(error);
export async function saveRoutine(runtime: Runtime, home: HomeRef, draft: AutomationDraft) {
  await runtime.host.call('automations.upsert', { automation: routineUpsert(draft), mustExist: true }, { env: home.environmentId });
}
/** The machine's automations that fire into its home session. */
function runLine(run: AutomationRun, clock: ClockFormat): string {
  const error = run.error && clockTimesIn(run.error, clock);
  const line = run.status === 'cancelled' && error ? `Cancelled · ${error}` : error || (automationRunFallbackLine(run) ?? run.status);
  const hint = automationRunPlace(run).hint;
  return hint ? `${line} · ${hint}` : line;
}
export function useRoutines(home: HomeRef | undefined) {
  const runtime = useRuntime();
  const [state, setState] = useState<{ key: string; rows?: Automation[]; error?: string }>();
  const key = home ? `${home.environmentId}:${home.sessionId}` : '';
  useEffect(() => {
    if (!home) return;
    const { machines } = runtime;
    return watchAutomations(rows => setState({ key, rows: rows.filter(row => row.targetSessionId === home.sessionId) }), error => setState(previous => ({ key, rows: previous?.key === key ? previous.rows : undefined, error })),
      home.environmentId, (topic, params, handlers, env) => machines.subscribe(topic, params, handlers, env ?? home.environmentId));
  }, [runtime, home, key]);
  return state?.key === key ? state : undefined;
}
export function RoutinePage({ id }: { id: string }) {
  const { home, profile } = useMini();
  return home ? <RoutineLoader key={home.sessionId} home={home} id={id} /> : <StatePanel mood="curious" title={`Finish setting up ${profile?.name ?? 'Mini'} first`} />;
}
function RoutineLoader({ home, id }: { home: HomeRef; id: string }) {
  const routines = useRoutines(home);
  if (!routines?.rows) return routines?.error ? <Text accessibilityRole="alert" style={styles.error}>{routines.error}</Text> : <RowsSkeleton label="Loading routine" rows={3} />;
  const routine = routines.rows.find(row => row.id === id);
  if (!routine) return <StatePanel mood="sad" title="Routine not found" />;
  return <RoutineForm key={id} home={home} routine={routine} />;
}
function statusRow(routine: Automation, clock: ClockFormat): { title: string; line: string } | undefined {
  const look = automationStatusLook(automationStatusFacts(routine), Date.now(), clock);
  if (!look.line) return undefined;
  return { title: look.row === 'A8' ? 'Next run' : 'Status', line: look.line };
}
function modelLine(agents: MachineAgents | undefined, routine: Automation): string {
  const model = rowModel(agents, routine), effort = model && effortSetting(model);
  return [model?.name ?? routine.model, effort && effortChoice(effort, routine.modelSettings ?? {}).shown].filter(Boolean).join(' · ');
}
function RoutineForm({ home, routine }: { home: HomeRef; routine: Automation }) {
  const runtime = useRuntime(), navigation = useLiveNavigation(), name = useBotName(), agents = useMachineAgents(home.environmentId);
  const [error, setError] = useState<string>();
  const [runs, setRuns] = useState<{ rows?: AutomationRun[]; at?: number; error?: string }>({});
  const clock = useClock(), runKey = `routine:${home.environmentId}:${routine.id}:run`;
  const ran = useStoreSelector(runtime.source.client.commands, state => state.get(runKey)?.kind);
  useEffect(() => {
    let alive = true;
    runtime.host.call('automations.runs.list', { id: routine.id }, { env: home.environmentId }).then(rows => { if (alive) setRuns({ rows: rows.map(viewRun), at: Date.now() }); }, failure => { if (alive) setRuns({ error: message(failure) }); });
    return () => { alive = false; };
  }, [runtime, home.environmentId, routine, ran]);
  async function pause(paused: boolean) {
    setError(undefined);
    try { await saveRoutine(runtime, home, { ...draftFromAutomation(routine), enabled: !paused }); } catch (failure) { setError(message(failure)); }
  }
  async function remove() {
    if (!await liveModals.openUntilClosed('confirm', { title: `Delete ${routine.name}?`, body: 'Its schedule and run history are deleted.', yes: 'Delete', danger: true })) return;
    try { await runtime.host.call('automations.delete', { id: routine.id }, { env: home.environmentId }); navigation.goBack(); } catch (failure) { setError(message(failure)); }
  }
  function askToChange() {
    runtime.drafts.change(home, withAgentRequest(runtime.drafts.read(home).text, routineChangeRequest(routine.name)));
    navigation.popTo('Home');
  }
  const status = statusRow(routine, clock), fallbacks = routine.fallbackModels ?? [];
  return <>
    <Group><Row title="Name" sub={routine.name} /><Row title={`What ${name} does`} sub={routine.prompt} /></Group>
    {routine.runtimeMode === 'full-access' && <Text style={type.meta}>{UNATTENDED_FULL_ACCESS}</Text>}
    <Group title="When">
      {routineConditions(routine.triggers, clock).map((condition, index) => <Row key={routine.triggers[index]?.id || index} title={condition.label} sub={condition.details.join(' · ') || undefined} />)}
      {status && <Row title={status.title} sub={status.line} />}
    </Group>
    <Group>
      <Row title="Delivers to" sub={`Your chat with ${name}`} />
      <Row title="Model" sub={modelLine(agents, routine)} />
      <Row title="Access" sub={RUNTIME_MODE_LABEL[routine.runtimeMode]} />
      <Row title="Backup models" sub={fallbacks.length ? fallbacks.map(entry => rowModel(agents, entry)?.name ?? entry.model).join(', ') : 'None'} />
      <Row title="Project" sub={projectName(routine.cwd)} />
      <Row title="Runs in" sub={automationCheckoutLabel(routine)} />
    </Group>
    <Group><Toggle title="Paused" icon="pause" value={!routine.enabled} onChange={paused => { void pause(paused); }} /><CopyId id={routine.id} /></Group>
    {error && <Text accessibilityRole="alert" style={styles.error}>{error}</Text>}
    <View style={styles.actions}><Button label={`Ask ${name} to change`} variant="quiet" onPress={askToChange} /></View>
    <Group title="Last runs">{runs.error ? <Row title="Runs unavailable" sub={runs.error} icon="circle-alert" /> : !runs.rows ? <RowsSkeleton label="Loading runs" rows={2} /> : runs.rows.length ? runs.rows.map(run => <Row key={run.id} title={formatAutomationRunAt(run.startedAt ?? run.createdAt, runs.at ?? 0, clock)} sub={runLine(run, clock)} icon={run.status === 'succeeded' ? 'circle-check' : run.status === 'failed' || run.status === 'interrupted' || run.status === 'cancelled' ? 'circle-x' : 'clock'} />) : <Row title="No runs yet" icon="clock" />}</Group>
    <CommandStatus operation={runKey} />
    <View style={styles.actions}><Button label="Run now" variant="quiet" disabled={ran === 'pending'} onPress={() => { void runtime.source.client.commands.execute(runKey, home.environmentId, 'automations.runNow', { id: routine.id }); }} /><Button label="Delete routine" variant="danger" onPress={remove} /></View>
  </>;
}
const styles = themed(() => StyleSheet.create({ actions: { flexDirection: 'row', flexWrap: 'wrap', gap: 8 }, error: { ...type.body, color: colors.attn } }));
