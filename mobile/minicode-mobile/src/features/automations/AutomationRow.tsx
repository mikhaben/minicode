import { memo, useCallback, useSyncExternalStore } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { automationStatusFacts, automationStatusLook, formatRelative, type Automation, type AutomationRunStatus, type AutomationTone } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import type { HostProject } from '@minicode/protocol';
import { useClock } from '@minicode/ui-native';
import type { MachineKey } from '../../data/machines';
import { subscribeSeconds } from '../../motion/clock';
import { font, radius, size } from '../../theme/type';
import { useStyles, useTheme } from '../../theme/ThemeProvider';
import { Icon } from '../../ui/Icon';
import { ProjectMark } from '../../ui/ProjectMark';
import { inRelative, isLive, nextRunOf, runStatus, triggerText } from './model';


/** Text that depends on the time, re-rendered on the shared 1 Hz clock only when it changes (PC-9). */
export const Clocked = memo(function Clocked({ format, style }: { format: (now: number) => string; style?: object }) {
  const subscribe = useCallback((listener: () => void) => subscribeSeconds(() => listener()), []);
  const text = useSyncExternalStore(subscribe, () => format(Date.now()));
  return text ? <Text numberOfLines={1} style={style}>{text}</Text> : null;
});

function subscribeTicks(listener: () => void) { return subscribeSeconds(() => listener()); }
/** The current minute (ms at its start) on the shared 1 Hz clock: a render with time-dependent text re-renders once a minute at most. */
export function useMinute(): number {
  return useSyncExternalStore(subscribeTicks, () => Math.floor(Date.now() / 60000) * 60000);
}

/** A run's status dot (mockup `.sdot`): green succeeded, red failed, blue live, grey otherwise. */
export const RunDot = memo(function RunDot({ status }: { status: AutomationRunStatus }) {
  const styles = useStyles(makeStyles);
  const { tone, label } = runStatus(status);
  return <View accessible accessibilityLabel={label} style={[styles.dot, styles[tone]]} />;
});

const TROUBLE_ROWS = new Set(['A1', 'A2', 'A3', 'A4', 'A7']);

function toneColour(tone: AutomationTone, theme: ThemeTokens): string {
  return tone === 'error' ? theme.failed : tone === 'warning' ? theme.needs : theme.textTertiary;
}

/** An automation row's top and bottom padding; the list starts this much above the page's content line. */
export const AUTOMATION_ROW_PADDING = 10;

/**
 * One automation in the list (mockup `autoRow`, app.js:589): its name with the latest run's dot
 * and age, or Off when it is turned off, then its first trigger with the time to the next run
 * and, across projects, the project. It turns on and off on its own page.
 */
export const AutomationRow = memo(function AutomationRow({ automation, project, machine, showProject, onOpen }: {
  automation: Automation; project?: HostProject; machine: MachineKey; showProject: boolean; onOpen: (id: string) => void;
}) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const { enabled, triggers } = automation;
  const first = triggers[0];
  const status = automation.lastRunStatus;
  const lastAt = automation.lastRunAt;
  const clock = useClock();
  const minute = useMinute();
  const look = automationStatusLook(automationStatusFacts(automation), minute, clock);
  const trouble = TROUBLE_ROWS.has(look.row) ? look : undefined;
  const summary = (now: number) => {
    const next = nextRunOf(automation);
    return `${first ? triggerText(first, clock, true) : 'No trigger'}${triggers.length > 1 ? ` +${triggers.length - 1}` : ''}${next === undefined ? '' : ` · ${inRelative(next, now)}`}`;
  };
  return <Pressable accessibilityRole="button" accessibilityLabel={`${automation.name}${enabled ? '' : ', off'}`} onPress={() => onOpen(automation.id)}
    style={({ pressed }) => [styles.row, pressed && styles.pressed]}>
    <View style={styles.line}>
      <Text numberOfLines={1} style={[styles.name, !enabled && styles.off]}>{automation.name}</Text>
      <View style={styles.status}>
        {trouble ? <Text numberOfLines={1} style={[styles.meta, { color: toneColour(trouble.tone, theme) }]}>{trouble.line}</Text>
          : !enabled ? <Text style={styles.meta}>Off</Text> : status ? <>
          <RunDot status={status} />
          {isLive(status) ? <Text style={styles.meta}>Running</Text>
            : lastAt ? <Clocked format={now => formatRelative(lastAt, now)} style={styles.meta} /> : null}
        </> : null}
      </View>
    </View>
    <View style={[styles.line, styles.second, !enabled && styles.off]}>
      <Icon name={first && first.kind !== 'time' ? (first.kind === 'gitlab' ? 'gitlab' : 'github') : 'clock'} size={font.meta} color={theme.textTertiary} />
      <Clocked format={summary} style={styles.summary} />
      {showProject && <>
        <Text style={styles.meta}>·</Text>
        <ProjectMark project={{ cwd: project?.cwd ?? automation.cwd, machine }} size={size.metaMascot} />
        <Text numberOfLines={1} style={styles.project}>{project?.name ?? automation.cwd}</Text>
      </>}
    </View>
  </Pressable>;
});

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  row: { paddingVertical: AUTOMATION_ROW_PADDING, paddingHorizontal: 12, borderRadius: radius.md },
  pressed: { backgroundColor: theme.fillControl },
  off: { opacity: 0.5 },
  line: { flexDirection: 'row', alignItems: 'center', gap: 6, minWidth: 0 },
  second: { marginTop: 4 },
  name: { flex: 1, color: theme.text, fontSize: font.rowTitle, fontWeight: '600', letterSpacing: -0.1 },
  status: { flexDirection: 'row', alignItems: 'center', gap: 6, marginLeft: 6 },
  summary: { flexShrink: 1, color: theme.textTertiary, fontSize: font.meta },
  project: { flexShrink: 2, color: theme.textTertiary, fontSize: font.meta },
  meta: { color: theme.textTertiary, fontSize: font.meta, fontVariant: ['tabular-nums'] },
  dot: { width: size.dot, height: size.dot, borderRadius: size.dot / 2 },
  green: { backgroundColor: theme.done },
  red: { backgroundColor: theme.failed },
  live: { backgroundColor: theme.working },
  grey: { backgroundColor: theme.textFaint },
});
