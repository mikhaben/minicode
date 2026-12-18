import type { CpuSample } from '@minicode/client';
import { appLabel, formatBytes, formatDiskBytes, MACHINE_STATUS_WORD, meterTone, runningSummary, usedPercent, type MeterTone } from '@minicode/core';
import type { DeviceView, MachineStats, RunningWork } from '@minicode/protocol';

/** The CPU bars: 36 in the owner-approved Machines mock (stats-and-notices 07-island), 72 s at the panel's 2 s reads. */
export const CPU_BARS = 36;
/** The newest samples as bar heights in percent, oldest first, led by an empty track for each sample not read yet. */
export function cpuBars(samples: readonly CpuSample[]): (number | undefined)[] {
  const recent = samples.slice(-CPU_BARS).map(sample => Math.min(100, Math.max(0, sample.value)));
  return [...Array.from({ length: CPU_BARS - recent.length }, () => undefined), ...recent];
}
export type MachineMeter = { label: string; percent?: number; foot: string; tone: MeterTone };
/** The meter tiles: each GPU, then memory and disk, with the share used and the line under it. */
export function machineMeters(stats: MachineStats): MachineMeter[] {
  const meter = (label: string, foot: string, percent?: number): MachineMeter => ({ label, foot, percent, tone: percent == null ? 'normal' : meterTone(percent) });
  const { memory, disk } = stats;
  return [
    ...stats.gpus.map(gpu => meter('GPU', gpu.name, gpu.usagePercent ?? undefined)),
    meter('Memory', `${formatBytes(memory.usedBytes)} of ${formatBytes(memory.totalBytes)}`, usedPercent(memory.usedBytes, memory.totalBytes)),
    ...(disk ? [meter('Disk', `${formatDiskBytes(Math.max(0, disk.totalBytes - disk.usedBytes))} free of ${formatDiskBytes(disk.totalBytes)}`, usedPercent(disk.usedBytes, disk.totalBytes))] : []),
  ];
}
/** The refusals that are This Mac's own service (stopped, never installed, or failed to start), which its controls clear. */
export const isLocalServiceRefusal = (reason: string) => reason === 'stopped' || reason === 'not_installed' || reason === 'start_failed';
/**
 * The capsule a conversation shows in its header line while its machine can't serve it. This Mac's own refusals offer the
 * action that clears them, and `local` (This Mac's service as its shell reads it) counts only for them: a start, restart or
 * update under way, or a service already up whose connection hasn't caught up, reads as Starting, and no action shows while
 * any lifecycle call runs. `waiting` keeps Starting, rather than offline, while a conversation that was starting reconnects.
 */
export type MachineIsland = { kind: 'stopped' | 'starting' | 'setup' | 'failed' | 'outdated' | 'offline'; title: string; detail?: string; action?: 'Start' | 'Install and Start' | 'Try again' };
export function machineIsland({ failure, local, offline, waiting }: { failure?: { reason: string; message: string }; local?: { busy?: string; error?: string; running: boolean }; offline: boolean; waiting: boolean }): MachineIsland | undefined {
  const own = !!failure && isLocalServiceRefusal(failure.reason);
  const starting: MachineIsland = { kind: 'starting', title: 'Starting the service…' };
  if (own && local?.error) return { kind: 'failed', title: 'The service on this Mac couldn’t start', detail: local.error, action: 'Try again' };
  if (own && (local?.busy === 'starting' || local?.busy === 'restarting' || local?.busy === 'updating' || local?.running)) return starting;
  const act = <T,>(action: T) => local?.busy ? undefined : action;
  if (!failure) return offline ? waiting ? starting : { kind: 'offline', title: 'Conversation offline' } : undefined;
  switch (failure.reason) {
    case 'stopped': return { kind: 'stopped', title: 'The service on this Mac is stopped', action: act('Start') };
    case 'not_installed': return { kind: 'setup', title: 'This Mac doesn’t have the service yet', action: act('Install and Start') };
    case 'start_failed': return { kind: 'failed', title: 'The service on this Mac couldn’t start', detail: failure.message, action: act('Try again') };
    case 'app_outdated': return { kind: 'outdated', title: 'This app is older than its backend', detail: 'Install the latest MiniBot.' };
    default: return { kind: 'offline', title: failure.message || 'Offline' };
  }
}
/**
 * This Mac's shared service as the Machines screen reads it. `detail` is the service's own words
 * (what an update waits for, why it was refused, why the service failed); `compared` says the
 * shell ordered a bundled build against an installed one, so `candidate` means something.
 */
export type MachineService = { installed: boolean; state: string; candidate?: string; busy?: string; detail?: string; compared?: boolean; protocolChanges?: boolean };
/** The desktop shell's `host_local_info`, as far as these rules read it. */
export type LocalServiceInfo = { installed: boolean; state: { state: string; detail?: string | null }; candidate: string; detail?: string | null; installedBuild?: { protocol: number } | null; candidateBuild?: { protocol: number } | null };
export function machineService(info: LocalServiceInfo | undefined, busy?: string): MachineService | undefined {
  if (!info) return undefined;
  // The shell reports its candidate explanation as the service's detail when the service has none of its own.
  const detail = info.state.detail && info.state.detail !== info.detail ? info.state.detail : undefined;
  const { installedBuild, candidateBuild } = info;
  return { installed: info.installed, state: info.state.state, candidate: info.candidate, busy, detail, compared: !!installedBuild && !!candidateBuild, protocolChanges: !!installedBuild && !!candidateBuild && installedBuild.protocol !== candidateBuild.protocol };
}
/**
 * What This Mac tells the user about its backend's build: an update that installs on its own once
 * running work ends, one that installs when the user chooses Update, an app older than the backend
 * (by build, or refused as `app_outdated` for an older protocol), or the service's own words for
 * a newer or unordered build it did not install. Without a build to install, the service's words
 * are no update notice.
 */
export type MachineNotice = { kind: 'update-ready'; waiting?: boolean } | { kind: 'update-available' } | { kind: 'app-outdated' } | { kind: 'update-failed'; detail: string };
/** How the daemon words its refusal while running work holds an update (backend `server/src/daemon/service.rs` `reserve`). */
const HELD_BY_WORK = 'running work holds the update';
export function machineNotice(service: MachineService | undefined, refusal?: string): MachineNotice | undefined {
  const candidate = service?.compared ? service.candidate : undefined;
  if (refusal === 'app_outdated' || candidate === 'older') return { kind: 'app-outdated' };
  if (!service?.installed) return undefined;
  if (service.state === 'update_pending' && (!service.detail || service.detail.startsWith(HELD_BY_WORK))) return { kind: 'update-ready', waiting: true };
  if (service.state === 'failed' || (candidate !== 'newer' && candidate !== 'unordered')) return undefined;
  if (service.detail) return { kind: 'update-failed', detail: service.detail };
  return candidate === 'newer' ? { kind: 'update-ready' } : { kind: 'update-available' };
}
/** The Machines pill's line for a notice, led by the service's state when it isn't up. */
export function machineNoticeLine(notice: MachineNotice, service?: MachineService): string {
  const line = notice.kind === 'update-ready' ? notice.waiting ? 'Update ready, waiting for running work' : 'Update ready'
    : notice.kind === 'update-available' ? 'Update available: this app bundles a different build'
    : notice.kind === 'app-outdated' ? 'This app is older than its backend. Install the latest MiniBot.' : `Update not installed: ${notice.detail}`;
  return !service || service.state === 'running' || service.state === 'update_pending' ? line : `${machineState(true, false, service)} · ${line}`;
}
/**
 * How Update installs on This Mac. A forced install stops the daemon when running work refuses it (desktop-service
 * `Service::update`), so a service that is up forces only after a confirmation, and an idle one installs unforced: work that
 * starts first refuses the install and the update waits. Unforced does nothing on a stopped service, an unordered build or
 * one whose install failed (`Lifecycle::update`), and fails on a different protocol, so those force too. Work that can't be
 * read on a daemon that is up might exist; `stops` names what a confirmed install stops.
 */
export type MachineUpdatePlan = { force: boolean; confirm: boolean; stops?: string };
export function machineUpdatePlan(service: MachineService | undefined, running: RunningWork | null): MachineUpdatePlan {
  if (!service || (service.state !== 'running' && service.state !== 'update_pending')) return { force: true, confirm: false };
  const stops = running ? runningSummary(running) ?? undefined : 'any running work';
  const force = !!stops || service.candidate === 'unordered' || !!service.protocolChanges || machineNotice(service)?.kind === 'update-failed';
  return { force, confirm: force, stops };
}
export type MachineControl = 'disconnect' | 'start' | 'restart' | 'stop' | 'update' | 'refresh';
export function machineControls(local: boolean, service?: MachineService): MachineControl[] {
  if (!local) return ['disconnect'];
  if (!service) return ['refresh'];
  if (!service.installed) return ['start'];
  if (service.state === 'starting') return [];
  if (service.state === 'starting_overdue') return ['restart'];
  const update: MachineControl[] = service.candidate === 'newer' || service.candidate === 'unordered' ? ['update'] : [];
  if (service.state === 'running' || service.state === 'update_pending') return [...update, 'restart', 'stop'];
  return [...update, 'start', ...(service.state === 'failed' ? ['refresh' as const] : [])];
}
export function machineState(local: boolean, online: boolean, service?: MachineService): string {
  if (!local) return MACHINE_STATUS_WORD[online ? 'online' : 'offline'];
  if (service?.busy) return `${service.busy[0].toUpperCase()}${service.busy.slice(1)}…`;
  if (!service) return 'Checking…';
  if (!service.installed) return 'Not installed';
  // A refused or failed update is the notice's to explain; the service itself still runs.
  if (service.state === 'running' && !service.detail && service.candidate === 'newer') return 'Update ready';
  if (service.state === 'running' && !service.detail && service.candidate === 'unordered') return 'Update available';
  return ({ running: 'Running', update_pending: 'Update pending', stopped: 'Stopped', starting: 'Starting…', starting_overdue: 'Starting…', failed: 'Failed' })[service.state] ?? 'Unknown';
}
export function canRenameDevice(local: boolean, own: string | undefined, device: DeviceView): boolean { return local || own === device.deviceId; }
export function deviceGroups(devices: readonly DeviceView[]) {
  return [...new Set(devices.map(device => device.app))].map(app => ({ app, label: app === 'minibot' ? 'MiniBot' : appLabel(app), devices: devices.filter(device => device.app === app) }));
}
export function deviceCountLabel(count: number | undefined): string {
  return count === undefined ? 'Loading devices…' : `${count} ${count === 1 ? 'device' : 'devices'}`;
}
