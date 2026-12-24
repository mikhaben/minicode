import { useRef, useState, type ReactNode } from 'react';
import { Pressable, ScrollView, StyleSheet, Text, View, type NativeScrollEvent, type NativeSyntheticEvent } from 'react-native';
import type { NativeStackNavigationProp } from '@react-navigation/native-stack';
import { automationDestinationLabel, automationFilterLabels, automationStatusFacts, automationStatusLook, effortLevelLabel, formatDayTime, projectName, RUNTIME_MODE_LABEL, UNATTENDED_FULL_ACCESS, type Automation } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import { copyText } from '../chat/copy';
import { retained, type Routes } from '../app/types';
import { useClock } from '@minicode/ui-native';
import { useConnection, useMachineState, type MachineKey } from '../data/machines';
import { useModelCatalog } from '../data/modelCatalog';
import { useIndexValue, useSessionIndex } from '../data/sessionIndex';
import { deleteAutomation, setAutomationEnabled } from '../features/automations/actions';
import { useMinute } from '../features/automations/AutomationRow';
import { Instructions } from '../features/automations/Instructions';
import { MissingAutomation } from '../features/automations/MissingAutomation';
import { automationChangeRequest, cronOf, isTimeTrigger, missedRunText, nextRunOf, placeOf, projectOf, triggerWords, workingCopyText } from '../features/automations/model';
import { useProjectsOn } from '../features/automations/scope';
import { retryAutomations, useAutomationDestination, useAutomations } from '../features/automations/store';
import { effortLabel, effortSetting, modelLabel } from '../features/sessionOptions';
import { openSheet } from '../sheets/sheetContext';
import { font, fontFamily, lineHeight, radius, size, space } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Button } from '../ui/Button';
import { useConnectionBanner } from '../ui/ConnectionBanner';
import { ControlRow } from '../ui/ControlRow';
import { FrostedPill } from '../ui/FrostedPill';
import { Group } from '../ui/Group';
import { HarnessLogo } from '../ui/HarnessLogo';
import { Icon } from '../ui/Icon';
import { HeaderButton, PageHeader, useScreenInsets } from '../ui/PageHeader';
import { Row } from '../ui/Row';
import { ScopeLabel } from '../ui/ScopeLabel';
import { StateView } from '../ui/StateView';
import { Switch } from '../ui/Switch';
import { toast } from '../ui/Toast';


type Props = { machine: MachineKey; id: string; navigation: NativeStackNavigationProp<Routes> };

/**
 * The automation page (mockup `autoView`, app.js:604), or why it cannot show. While the machine
 * cannot take a change, the automation it last listed reads under its banner.
 */
export function AutomationScreen(props: Props) {
  const automations = useAutomations(props.machine);
  const automation = automations.rows.find(row => row.id === props.id);
  if (automation) return <AutomationView {...props} automation={automation} error={automations.error} />;
  return <MissingAutomation machine={props.machine} title="Automation" state={automations} />;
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
  // The switch shows its new value until the saved list changes `enabled` or the save fails.
  const [pending, setPending] = useState<{ value: boolean; base: boolean }>();
  const switching = pending !== undefined && pending.base === automation.enabled;
  const enabled = switching ? pending.value : automation.enabled;
  const now = useMinute();
  const clock = useClock();
  const triggers = automation.triggers;
  const next = nextRunOf({ enabled, triggers, nextRunAt: automation.nextRunAt });
  const look = automationStatusLook(automationStatusFacts(automation), now, clock);
  const pause = !enabled && (look.broken || automation.pauseCause) ? look.line : undefined;
  const setting = effortSetting(catalog?.models[automation.harness]?.find(model => model.id === automation.model));
  const values = automation.modelSettings ?? {};
  const effort = values.reasoningEffort && setting?.id === 'reasoningEffort' ? effortLabel(setting, values)
    : values.reasoningEffort ? effortLevelLabel('reasoningEffort', values.reasoningEffort) : values.effort;
  const fallbacks = automation.fallbackModels ?? [];
  const access = automation.runtimeMode;

  const scroll = useRef<ScrollView>(null);
  const viewport = useRef({ offset: 0, height: 0 });
  const card = useRef({ y: 0, height: 0 });
  const [expanded, setExpanded] = useState(false);
  const [reading, setReading] = useState(false);
  function placePill() {
    const end = viewport.current.offset + viewport.current.height - bottom;
    setReading(card.current.y + size.hit * 2 < end && card.current.y + card.current.height > end);
  }
  function trackScroll(event: NativeSyntheticEvent<NativeScrollEvent>) {
    viewport.current.offset = event.nativeEvent.contentOffset.y;
    placePill();
  }
  function toggleInstructions() {
    setExpanded(!expanded);
    const start = card.current.y - top;
    if (!expanded || viewport.current.offset <= start) return;
    viewport.current.offset = start;
    scroll.current?.scrollTo({ y: start, animated: false });
  }

  function toggle(value: boolean) {
    setPending({ value, base: automation.enabled });
    void setAutomationEnabled(machine, automation, value).then(result => { if (!result.ok) toast({ text: result.message }); setPending(undefined); });
  }
  async function more() {
    const action = await openSheet('auto-more', { id: automation.id, machine });
    if (action === 'copy') await copyText(automation.id);
    if (action === 'delete') await remove();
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

  return <View style={plain.page}>
    <ScrollView ref={scroll} contentContainerStyle={[styles.content, { paddingTop: top, paddingBottom: bottom }]} scrollEventThrottle={16}
      onLayout={event => { viewport.current.height = event.nativeEvent.layout.height; placePill(); }}
      onScroll={expanded ? trackScroll : undefined} onScrollEndDrag={trackScroll} onMomentumScrollEnd={trackScroll}>
      {error && <StateView message={error} onRetry={() => retryAutomations(machine)} />}
      <Group>
        <ControlRow title="Enabled" subtitle={pause ?? (next === undefined ? undefined : `Next: ${formatDayTime(next, now, clock)}`)} subtitleColor={pause && look.broken ? theme.needs : undefined}>
          <Switch label="Enabled" value={enabled} disabled={!online || switching} onChange={toggle} />
        </ControlRow>
        <Row title="Runs" chevron onPress={() => navigation.push('AutomationRuns', { machine, id: automation.id })} />
      </Group>
      <Group>
        {triggers.map((trigger, index) => {
          const cron = cronOf(trigger);
          return <Fact key={trigger.id} label={index ? 'Or' : 'When'} text={triggerWords(trigger, clock)}
            icon={<Icon name={trigger.kind === 'time' ? 'clock' : trigger.kind === 'gitlab' ? 'gitlab' : 'github'} size={size.rowIcon} color={theme.textTertiary} />}>
            {cron && <View style={styles.cron}><Text style={styles.cronText}>{cron}</Text></View>}
            {automationFilterLabels(trigger).map(line => <Text key={line} style={styles.label}>{line}</Text>)}
          </Fact>;
        })}
        <Delivery machine={machine} automation={automation} onOpen={chat => navigation.push('Chat', chat)} fallbackProject={project?.id} />
      </Group>
      <View onLayout={event => { card.current = event.nativeEvent.layout; placePill(); }}>
        <Instructions text={automation.prompt} expanded={expanded} onToggle={toggleInstructions} />
      </View>
      <Group>
        <Row title="Model" trailing={<View style={styles.model}>
          <HarnessLogo harness={automation.harness} size={15} />
          <Text numberOfLines={1} style={styles.modelName}>{[modelLabel(automation.model, automation.harness, catalog), effort].filter(Boolean).join(' · ')}</Text>
        </View>} />
        <Row title="Access" value={RUNTIME_MODE_LABEL[access]} subtitle={access === 'full-access' ? UNATTENDED_FULL_ACCESS : undefined} />
        <Row title="Runs in" value={workingCopyText(automation)} />
        <Row title="Fallback models" wrap {...(fallbacks.length
          ? { subtitle: fallbacks.map(fallback => modelLabel(fallback.model, fallback.harness, catalog)).join(', ') } : { value: 'None' })} />
        {triggers.some(isTimeTrigger) && <Row title="If a run is missed" value={missedRunText(automation.missedRunGraceMinutes)} />}
      </Group>
      <Button label="Ask agent to change" icon="bot" onPress={askToChange} />
    </ScrollView>
    {expanded && reading && <View pointerEvents="box-none" style={[styles.pill, { bottom: bottom + space.sm }]}>
      <FrostedPill icon="up" label="Show less" accessibilityLabel="Show less" onPress={toggleInstructions} />
    </View>}
    <PageHeader title={automation.name}
      subtitle={<ScopeLabel tone="subtitle" {...(project ? { project } : {})} name={project?.name ?? projectName(place.path)}
        machineKey={machine} machineName={machineName} />}
      trailing={<HeaderButton icon="more" label="More actions" onPress={() => { void more(); }} />} />
  </View>;
}

function Delivery({ machine, automation, fallbackProject, onOpen }: {
  machine: MachineKey; automation: Automation; fallbackProject?: string; onOpen: (chat: Routes['Chat']) => void;
}) {
  const theme = useTheme();
  const target = automation.targetSessionId;
  const destination = useAutomationDestination(machine, target);
  const summary = useIndexValue(useSessionIndex(machine), index => target ? index.getSummary(target) : undefined);
  if (!target) return <Fact label="Delivery" text={automation.reuseSession ? 'The last run’s chat' : 'A new chat each run'}
    icon={<Icon name="message" size={size.rowIcon} color={theme.textTertiary} />} />;
  const state = destination.kind === 'deleted' ? 'deleted' : automation.targetSession?.state;
  const title = destination.kind === 'session' ? destination.title : automation.targetSession?.title?.trim() || automationDestinationLabel(destination);
  const projectId = summary?.projectId ?? fallbackProject;
  return <Fact label="Delivery" text={title} lost={state === 'deleted' || state === 'archived'}
    icon={summary ? <HarnessLogo harness={summary.harness} size={size.rowIcon} /> : <Icon name="message" size={size.rowIcon} color={theme.textTertiary} />}
    onPress={state === 'deleted' ? undefined : () => onOpen({ machine, sessionId: target, ...(projectId === undefined ? {} : { projectId }) })} />;
}

function Fact({ icon, label, text, lost = false, onPress, children }: { icon: ReactNode; label: string; text: string; lost?: boolean; onPress?: () => void; children?: ReactNode }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const body = <>
    <View style={styles.icon}>{icon}</View>
    <View style={styles.middle}>
      <Text style={styles.label}>{label}</Text>
      <Text style={[styles.text, lost && styles.lost]}>{text}</Text>
      {children}
    </View>
    {onPress && <View style={styles.chevron}><Icon name="right" size={14} color={theme.textFaint} /></View>}
  </>;
  return onPress
    ? <Pressable accessibilityRole="button" accessibilityLabel={`${label}, ${text}`} onPress={onPress} style={({ pressed }) => [styles.fact, pressed && styles.pressed]}>{body}</Pressable>
    : <View accessible style={styles.fact}>{body}</View>;
}

const plain = StyleSheet.create({ page: { flex: 1 } });
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  content: { paddingHorizontal: 14, gap: 14 },
  fact: { flexDirection: 'row', gap: 12, minHeight: size.groupRow, paddingVertical: 10, paddingHorizontal: 14 },
  pressed: { backgroundColor: theme.fillSubtle },
  icon: { width: 22, height: 22, marginTop: lineHeight.meta, alignItems: 'center', justifyContent: 'center' },
  middle: { flex: 1, minWidth: 0, gap: 2 },
  label: { color: theme.textTertiary, fontSize: font.meta, lineHeight: lineHeight.meta },
  text: { color: theme.text, fontSize: font.body, fontWeight: '500' },
  lost: { color: theme.needs, textDecorationLine: 'line-through' },
  cron: { alignSelf: 'flex-start', marginTop: 4, paddingVertical: 3, paddingHorizontal: 7, borderRadius: radius.xs, backgroundColor: theme.fillControl },
  cronText: { color: theme.textSecondary, fontFamily: fontFamily.mono, fontSize: font.code },
  chevron: { alignSelf: 'center' },
  model: { flexShrink: 1, maxWidth: '60%', flexDirection: 'row', alignItems: 'center', gap: 6 },
  modelName: { flexShrink: 1, color: theme.textTertiary, fontSize: font.meta },
  pill: { position: 'absolute', left: 0, right: 0, alignItems: 'center' },
});
