import { memo, type ReactNode } from 'react';
import { ScrollView, StyleSheet, Text, View } from 'react-native';
import type { NativeStackScreenProps } from '@react-navigation/native-stack';
import { formatBytes, formatDiskBytes, meterTone, usedPercent, type MonitorState } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import type { CpuStats, DiskStats, GpuStats, MemoryStats } from '@minicode/protocol';
import { reasonText } from '../app/failure';
import type { Routes } from '../app/types';
import { useMachineState } from '../data/machines';
import { useMachineStats } from '../features/monitor/stats';
import { LoadBar } from '../features/monitor/ui/LoadBar';
import { Sparkline } from '../features/monitor/ui/Sparkline';
import { font, radius, space } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { ErrorState } from '../ui/ErrorState';
import { Unreachable } from '../ui/MachineGate';
import { LiveDot } from '../ui/LiveDot';
import { PageHeader, useScreenInsets } from '../ui/PageHeader';


const SPARK_HEIGHT = 56;
const NO_HISTORY: readonly number[] = [];

function toneColor(theme: ThemeTokens, percent: number | null | undefined): string {
  if (percent == null) return theme.working;
  const tone = meterTone(percent);
  return tone === 'hot' ? theme.failed : tone === 'warm' ? theme.needs : theme.working;
}
function figureText(percent: number | null | undefined): string {
  return percent == null ? '—' : String(Math.round(percent));
}

/**
 * One section: a quiet title and detail, one big percent with an aside on its baseline, then the
 * section's sparkline or bar. While the first sample is read every value is a dash, so the cards
 * keep their size when it arrives.
 */
const Section = memo(function Section({ title, detail, percent, aside, label, children }: {
  title: string; detail?: string; percent: number | null | undefined; aside?: string; label: string; children: ReactNode;
}) {
  const styles = useStyles(makeStyles);
  const tone = percent == null ? undefined : meterTone(percent);
  return <View style={styles.card}>
    <View accessible accessibilityLabel={label} style={styles.summary}>
      <View style={styles.head}>
        <Text style={styles.title}>{title}</Text>
        {detail ? <Text numberOfLines={1} style={styles.detail}>{detail}</Text> : null}
      </View>
      <View style={styles.figureRow}>
        <Text style={[styles.figure, tone === 'warm' && styles.warm, tone === 'hot' && styles.hot]}>
          {figureText(percent)}{percent == null ? null : <Text style={styles.unit}>%</Text>}
        </Text>
        {aside ? <Text numberOfLines={1} style={styles.aside}>{aside}</Text> : null}
      </View>
    </View>
    {children}
  </View>;
});

function spoken(title: string, percent: number | null | undefined, ...parts: (string | undefined)[]): string {
  return [title, percent == null ? 'no reading' : `${Math.round(percent)} percent`, ...parts].filter(Boolean).join(', ');
}

function CpuSection({ cpu, history }: { cpu?: CpuStats; history: readonly number[] }) {
  const theme = useTheme();
  const percent = cpu?.usagePercent;
  const cores = cpu ? `${cpu.cores} ${cpu.cores === 1 ? 'core' : 'cores'}` : undefined;
  return <Section title="CPU" detail={cpu?.model} percent={percent} aside={cores} label={spoken('CPU', percent, cpu?.model, cores)}>
    <Sparkline values={history} color={toneColor(theme, percent)} height={SPARK_HEIGHT} />
  </Section>;
}

function GpuSection({ gpu, title, history }: { gpu?: GpuStats; title: string; history: readonly number[] }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const percent = gpu?.usagePercent;
  const vram = gpu?.memoryTotalBytes != null && gpu.memoryUsedBytes != null ? { used: gpu.memoryUsedBytes, total: gpu.memoryTotalBytes } : undefined;
  const vramText = vram ? `${formatBytes(vram.used)} of ${formatBytes(vram.total)}` : undefined;
  return <Section title={title} detail={gpu?.name} percent={percent} label={spoken(title, percent, gpu?.name, vramText && `video memory ${vramText}`)}>
    <Sparkline values={history} color={toneColor(theme, percent)} height={SPARK_HEIGHT} />
    {vram && <View style={styles.vram}>
      <Text style={styles.vramLabel}>VRAM</Text>
      <LoadBar thin percent={usedPercent(vram.used, vram.total)} color={toneColor(theme, usedPercent(vram.used, vram.total))} />
      <Text numberOfLines={1} style={styles.vramValue}>{vramText}</Text>
    </View>}
  </Section>;
}

/** Memory in binary units with no free line; disk in decimal units with its free space. */
function SpaceSection({ title, value, disk }: { title: string; value?: MemoryStats | DiskStats; disk: boolean }) {
  const theme = useTheme();
  const format = disk ? formatDiskBytes : formatBytes;
  const percent = value ? usedPercent(value.usedBytes, value.totalBytes) : undefined;
  const aside = value ? `${format(value.usedBytes)} of ${format(value.totalBytes)}` : undefined;
  const detail = value && disk ? `${format(Math.max(0, value.totalBytes - value.usedBytes))} free` : undefined;
  return <Section title={title} detail={detail} percent={percent} aside={aside} label={spoken(title, percent, aside, detail)}>
    <LoadBar percent={percent ?? 0} color={toneColor(theme, percent)} />
  </Section>;
}

/**
 * The sections from a live sample, or all four with dashes while the first one is read. A sample
 * without GPUs or without a disk reading drops that section.
 */
function Sections({ state }: { state: Extract<MonitorState, { kind: 'reading' | 'live' }> }) {
  const live = state.kind === 'live' ? state : undefined;
  const gpus = live?.stats.gpus;
  return <>
    <CpuSection cpu={live?.stats.cpu} history={live?.cpu ?? NO_HISTORY} />
    {!gpus ? <GpuSection title="GPU" history={NO_HISTORY} />
      : gpus.map((gpu, index) => <GpuSection key={index} gpu={gpu} title={gpus.length === 1 ? 'GPU' : `GPU ${index + 1}`} history={live.gpus[index] ?? NO_HISTORY} />)}
    <SpaceSection title="Memory" value={live?.stats.memory} disk={false} />
    {(!live || live.stats.disk) && <SpaceSection title="Disk" value={live?.stats.disk ?? undefined} disk />}
  </>;
}

/**
 * A live machine's CPU, GPU, memory and disk load (machine monitor D09–D11), pushed from its page.
 * A machine that cannot answer, an old daemon and a failed subscription each replace the sections
 * with an empty or error state.
 */
export function MachineMonitorScreen({ route }: NativeStackScreenProps<Routes, 'MachineMonitor'>) {
  const styles = useStyles(makeStyles);
  const { top, bottom } = useScreenInsets();
  const { machineId } = route.params;
  const { state, retry } = useMachineStats(machineId);
  const view = useMachineState(machineId);
  const name = view?.name;
  let body: ReactNode;
  switch (state.kind) {
    case 'reading': case 'live': body = <Sections state={state} />; break;
    case 'offline': body = view && view.state.kind !== 'connected' ? <Unreachable machineKey={machineId} machineName={view.name} state={view.state} />
      : <ErrorState context="machine" error={`${name ?? 'This machine'} is offline`} />; break;
    case 'error': body = <ErrorState context="machine" error={state.reason ? `Monitor unavailable: ${reasonText(state.reason)}` : state.message} onRetry={retry} />; break;
  }
  // Without sections, the state fills the page and holds still, as an empty state does (D91).
  const still = state.kind !== 'reading' && state.kind !== 'live';
  return <View style={styles.page}>
    <ScrollView scrollEnabled={!still} contentContainerStyle={[styles.content, still && styles.still, { paddingTop: top, paddingBottom: bottom }]}>{body}</ScrollView>
    <PageHeader title="Monitor" subtitle={name} trailing={state.kind === 'live' ? <View style={styles.live}><LiveDot label="Live" tone="on" /></View> : undefined} />
  </View>;
}
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  page: { flex: 1 },
  content: { paddingHorizontal: 14, gap: space.md },
  card: { borderRadius: radius.lg, backgroundColor: theme.fillSubtle, padding: space.lg, gap: space.md, overflow: 'hidden' },
  still: { flexGrow: 1 },
  summary: { gap: 2 },
  head: { flexDirection: 'row', alignItems: 'baseline', gap: space.md },
  title: { color: theme.textSecondary, fontSize: font.cardHeader, fontWeight: '600' },
  detail: { flex: 1, textAlign: 'right', color: theme.textTertiary, fontSize: font.meta },
  figureRow: { flexDirection: 'row', alignItems: 'baseline', gap: space.md },
  figure: { color: theme.text, fontSize: 40, lineHeight: 46, fontWeight: '600', letterSpacing: -1, fontVariant: ['tabular-nums'] },
  warm: { color: theme.needs },
  hot: { color: theme.failed },
  unit: { color: theme.textTertiary, fontSize: font.emptyTitle, fontWeight: '500', letterSpacing: 0 },
  aside: { flex: 1, textAlign: 'right', color: theme.textTertiary, fontSize: font.meta, fontVariant: ['tabular-nums'] },
  vram: { flexDirection: 'row', alignItems: 'center', gap: 10 },
  vramLabel: { color: theme.textTertiary, fontSize: font.meta, fontWeight: '600', letterSpacing: 0.4 },
  vramValue: { color: theme.textTertiary, fontSize: font.meta, fontVariant: ['tabular-nums'] },
  live: { paddingHorizontal: space.sm },
});
