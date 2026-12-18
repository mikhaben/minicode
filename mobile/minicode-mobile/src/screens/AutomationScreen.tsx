import { useState } from 'react';
import { ScrollView, StyleSheet, Text, View } from 'react-native';
import type { NativeStackNavigationProp } from '@react-navigation/native-stack';
import { automationCheckoutLabel, automationDestinationLabel, automationFilterLabels, automationRunPlace, automationStatusFacts, automationStatusLook, clockTimesIn, effortLevelLabel, formatDayTime, projectName, RUNTIME_MODE_LABEL, UNATTENDED_FULL_ACCESS, type Automation, type AutomationRun } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import { useCopy } from '../chat/copy';
import { retained, type Routes } from '../app/types';
import { useClock } from '@minicode/ui-native';
import { useConnection, useMachineState, type MachineKey } from '../data/machines';
import { useModelCatalog } from '../data/modelCatalog';
import { getSessionIndex } from '../data/sessionIndex';
import { deleteAutomation, setAutomationEnabled } from '../features/automations/actions';
import { RunDot, useMinute } from '../features/automations/AutomationRow';
import { automationChangeRequest, nextRunOf, placeOf, projectOf, runDetail, triggerText } from '../features/automations/model';
import { useProjectsOn } from '../features/automations/scope';
import { retryAutomations, useAutomationDestination, useAutomationRuns, useAutomations } from '../features/automations/store';
import { effortLabel, effortSetting, modelLabel } from '../features/sessionOptions';
import { openSheet } from '../sheets/sheetContext';
import { font, radius, size } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { useConnectionBanner } from '../ui/ConnectionBanner';
import { ControlRow } from '../ui/ControlRow';
import { ErrorState } from '../ui/ErrorState';
import { Group } from '../ui/Group';
import { HarnessLogo } from '../ui/HarnessLogo';
import { Icon } from '../ui/Icon';
import { LoadingState } from '../ui/LoadingState';
import { Unreachable, useUnreachable } from '../ui/MachineGate';
import { PageHeader, useScreenInsets } from '../ui/PageHeader';
import { Row } from '../ui/Row';
import { ScopeLabel } from '../ui/ScopeLabel';
import { StateView } from '../ui/StateView';
import { Switch } from '../ui/Switch';
import { TextButton } from '../ui/TextButton';
import { toast } from '../ui/Toast';
import { Markdown } from '../chat/Markdown';


type Props = { machine: MachineKey; id: string; navigation: NativeStackNavigationProp<Routes> };

/**
 * The automation page (mockup `autoView`, app.js:604), or why it cannot show. While the machine
 * cannot take a change, the automation it last listed reads under its banner.
 */
export function AutomationScreen(props: Props) {
  const { rows, loaded, error } = useAutomations(props.machine);
  const unreachable = useUnreachable(props.machine);
  const automation = rows.find(row => row.id === props.id);
  if (automation) return <AutomationView {...props} automation={automation} error={error} />;
  return <Missing machine={props.machine} unreachable={unreachable} message={error ?? (loaded ? 'This automation was deleted' : 'Loading automation')} loading={!loaded && !error} retry={error ? () => retryAutomations(props.machine) : undefined} />;
}
/** Without the automation: why its machine cannot answer, else loading or the error. */
function Missing({ machine, unreachable, message, loading, retry }: {
  machine: MachineKey; unreachable: ReturnType<typeof useUnreachable>; message: string; loading: boolean; retry?: () => void;
}) {
  const { top } = useScreenInsets();
  return <View style={plain.page}>
    <View style={[plain.page, { paddingTop: top }]}>
      {unreachable ? <Unreachable machineKey={machine} machineName={unreachable.name} state={unreachable.state} />
        : loading ? <LoadingState label={message} /> : <ErrorState context="automations" error={message} onRetry={retry} />}
    </View>
    <PageHeader title="Automation" />
  </View>;
}

function AutomationView({ machine, automation, navigation, error }: Props & { automation: Automation; error?: string }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const { top, bottom } = useScreenInsets();
  useConnectionBanner([machine]);
  const online = useConnection(machine)?.status.kind === 'open';
  const machineName = useMachineState(machine)?.name ?? machine;
  const place = placeOf(automation.cwd);
  const project = projectOf(retained(useProjectsOn(machine)) ?? [], automation.cwd);
  const catalog = retained(useModelCatalog(machine).state);
  const runs = useAutomationRuns(machine, automation.id, `${automation.lastRunAt ?? ''}:${automation.lastRunStatus ?? ''}:${automation.updatedAt}`);
  const listed = retained(runs.state);
  // The switch shows its new value until the saved list changes `enabled` or the save fails.
  const [pending, setPending] = useState<{ value: boolean; base: boolean }>();
  const switching = pending !== undefined && pending.base === automation.enabled;
  const enabled = switching ? pending.value : automation.enabled;
  const now = useMinute();
  const clock = useClock();
  const triggers = automation.triggers;
  const next = nextRunOf({ enabled, triggers, nextRunAt: automation.nextRunAt });
  const look = automationStatusLook(automationStatusFacts(automation), now, clock);
  const { copied, copy } = useCopy();
  const setting = effortSetting(catalog?.models[automation.harness]?.find(model => model.id === automation.model));
  const values = automation.modelSettings ?? {};
  const effort = values.reasoningEffort && setting?.id === 'reasoningEffort' ? effortLabel(setting, values)
    : values.reasoningEffort ? effortLevelLabel('reasoningEffort', values.reasoningEffort) : values.effort;
  const fallbacks = automation.fallbackModels ?? [];
  const destination = useAutomationDestination(machine, automation.targetSessionId);
  const access = automation.runtimeMode;

  function toggle(value: boolean) {
    setPending({ value, base: automation.enabled });
    void setAutomationEnabled(machine, automation, value).then(result => { if (!result.ok) toast({ text: result.message }); setPending(undefined); });
  }
  async function remove() {
    if (!await openSheet('auto-delete', { name: automation.name, machine: machineName })) return;
    const failed = await deleteAutomation(machine, automation.id);
    if (failed) { toast({ text: failed }); return; }
    toast({ text: 'Automation deleted' });
    navigation.goBack();
  }
  function askToChange() {
    navigation.push('NewSession', { machine, ...(project ? { projectId: project.id } : {}), prefill: automationChangeRequest(automation) });
  }
  /** The run's session on this machine; a run launched on one of its SSH machines has none the phone can open (root D21). */
  function target(run: AutomationRun): Routes['Chat'] | undefined {
    if (!run.sessionId || (run.environmentId != null && run.environmentId !== machine)) return undefined;
    if (run.session && !automationRunPlace(run).opens) return undefined;
    const projectId = getSessionIndex(machine).getSummary(run.sessionId)?.projectId ?? project?.id;
    return { machine, sessionId: run.sessionId, ...(projectId === undefined ? {} : { projectId }) };
  }

  return <View style={plain.page}>
    <ScrollView contentContainerStyle={[styles.content, { paddingTop: top, paddingBottom: bottom }]}>
      {error && <StateView message={error} onRetry={() => retryAutomations(machine)} />}
      <View style={styles.prompt}>
        <Markdown text={automation.prompt} bleed={PROMPT_INSET} />
      </View>
      <View style={styles.gap}>
        <Group>
          <ControlRow title="Enabled" icon="automation" subtitle={next === undefined ? undefined : `Next: ${formatDayTime(next, now, clock)}`}><Switch label="Enabled" value={enabled} disabled={!online || switching} onChange={toggle} /></ControlRow>
          {look.row === 'A8' || look.row === 'A9' ? null : <Row title="Status" value={look.line} />}
          {triggers.map(trigger => <View key={trigger.id} accessible style={styles.trigger}>
            <View style={styles.icon}><Icon name={trigger.kind === 'time' ? 'clock' : trigger.kind === 'gitlab' ? 'gitlab' : 'github'} size={size.rowIcon} color={theme.textTertiary} /></View>
            <View style={styles.middle}>
              <Text numberOfLines={1} style={styles.triggerText}>{triggerText(trigger, clock)}</Text>
              {automationFilterLabels(trigger).map(line => <Text key={line} numberOfLines={1} style={styles.filterText}>{line}</Text>)}
            </View>
          </View>)}
        </Group>
      </View>
      <View style={styles.gap}>
        <Group>
          <Row title="Model" lead={<HarnessLogo harness={automation.harness} size={size.rowIcon} />}
            value={[modelLabel(automation.model, automation.harness, catalog), effort].filter(Boolean).join(' · ')} />
          <Row title="Access" value={RUNTIME_MODE_LABEL[access]} subtitle={access === 'full-access' ? UNATTENDED_FULL_ACCESS : undefined} />
          {automation.targetSessionId ? null : <Row title="Fallback models" wrap
            subtitle={fallbacks.length ? fallbacks.map(fallback => modelLabel(fallback.model, fallback.harness, catalog)).join(', ') : 'None'} />}
          <Row title="Runs in" value={automationDestinationLabel(destination)} />
          <Row title="Checkout" icon={automation.workspaceMode === 'current' ? 'folder' : 'branch'} value={automationCheckoutLabel(automation)} />
          <Row title="ID" value={automation.id} accessibilityLabel="Copy automation ID" onPress={() => copy(automation.id)}
            trailing={<Icon name={copied ? 'tick' : 'copy'} size={size.rowIcon} color={theme.textTertiary} />} />
        </Group>
      </View>
      <View style={styles.gap}>
        <Group>
          <Row title="Ask agent to change" icon="bot" chevron onPress={askToChange} />
        </Group>
      </View>
      <Group label="Runs">
        {runs.state.kind === 'error' && (listed
          ? <StateView message={runs.state.message} onRetry={runs.reload} />
          : <ErrorState inline context="automations" error={runs.state.message} onRetry={runs.reload} />)}
        {!listed ? (runs.state.kind === 'loading' ? <StateView message="Loading runs" loading /> : null)
          : listed.length === 0 ? <Row title="No runs yet" />
          : listed.map(run => {
            const chat = target(run);
            const label = formatDayTime(run.scheduledFor, now, clock);
            const hint = run.session ? automationRunPlace(run).hint : null;
            const detail = clockTimesIn([runDetail(run, now), hint].filter(Boolean).join(' · '), clock);
            return <Row key={run.id} title={label} subtitle={detail} lead={<RunDot status={run.status} />} chevron={!!chat}
              accessibilityLabel={`${label}, ${detail}`} onPress={chat ? () => navigation.push('Chat', chat) : undefined} />;
          })}
      </Group>
    </ScrollView>
    <PageHeader title={automation.name}
      subtitle={<ScopeLabel tone="subtitle" {...(project ? { project } : {})} name={project?.name ?? projectName(place.path)}
        machineKey={machine} machineName={machineName} />}
      trailing={<TextButton label="Delete" tone="danger" disabled={!online} onPress={() => { void remove(); }} />} />
  </View>;
}

/** The prompt card's side padding, out to which a wide table in the prompt scrolls. */
const PROMPT_INSET = 16;
const plain = StyleSheet.create({ page: { flex: 1 } });
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  content: { paddingHorizontal: 14 },
  prompt: { borderRadius: radius.lg, backgroundColor: theme.fillSubtle, paddingVertical: 14, paddingHorizontal: PROMPT_INSET },
  gap: { marginTop: 14 },
  trigger: { flexDirection: 'row', alignItems: 'center', gap: 12, minHeight: size.groupRow, paddingVertical: 10, paddingHorizontal: 14 },
  icon: { width: 22, height: 22, alignItems: 'center', justifyContent: 'center' },
  middle: { flex: 1, minWidth: 0, gap: 2 },
  triggerText: { color: theme.text, fontSize: font.body, fontWeight: '500' },
  filterText: { color: theme.textTertiary, fontSize: font.meta },
});
