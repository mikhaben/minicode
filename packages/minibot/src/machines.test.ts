import { appendCpuSample } from '@minicode/client';
import type { DeviceView } from '@minicode/protocol';
import { canRenameDevice, cpuBars, deviceCountLabel, machineControls, machineIsland, machineMeters, machineNotice, machineNoticeLine, machineService, machineState, machineUpdatePlan } from './index';

// R12: a remote machine never acquires local service controls. The name and icon moved to the header pencil (owner Q5),
// and Update leads Restart and Stop when one exists (owner's order).
test.each([
  [false, true, undefined, 'Online', ['disconnect']],
  [false, false, undefined, 'Offline', ['disconnect']],
  [true, false, { installed: false, state: 'stopped' }, 'Not installed', ['start']],
  [true, false, { installed: true, state: 'stopped' }, 'Stopped', ['start']],
  [true, false, { installed: true, state: 'starting', candidate: 'newer' }, 'Starting…', []],
  [true, false, { installed: true, state: 'starting_overdue', candidate: 'newer' }, 'Starting…', ['restart']],
  [true, true, { installed: true, state: 'running' }, 'Running', ['restart', 'stop']],
  [true, false, { installed: true, state: 'running' }, 'Running', ['restart', 'stop']],
  [true, true, { installed: true, state: 'running', candidate: 'newer' }, 'Update ready', ['update', 'restart', 'stop']],
  [true, true, { installed: true, state: 'update_pending', candidate: 'newer' }, 'Update pending', ['update', 'restart', 'stop']],
  [true, true, { installed: true, state: 'running', candidate: 'unordered' }, 'Update available', ['update', 'restart', 'stop']],
  [true, true, { installed: true, state: 'running', candidate: 'newer', detail: 'schema_changed: nothing was installed' }, 'Running', ['update', 'restart', 'stop']],
  [true, false, { installed: true, state: 'stopped', candidate: 'newer' }, 'Stopped', ['update', 'start']],
] as const)('maps machine kind and service state (%s, %s, %j)', (local, online, service, label, controls) => {
  expect(machineState(local, online, service)).toBe(label);
  expect(machineControls(local, service)).toEqual(controls);
});

test('device counts distinguish loading, singular and plural', () => {
  expect(deviceCountLabel(undefined)).toBe('Loading devices…');
  expect(deviceCountLabel(0)).toBe('0 devices');
  expect(deviceCountLabel(1)).toBe('1 device');
  expect(deviceCountLabel(2)).toBe('2 devices');
});

// Defects: bars that grow from the left, keep the oldest samples instead of the newest, or overflow their 0–100 track.
test('CPU bars keep the newest 36 samples, right-aligned, clamped to the track', () => {
  expect(cpuBars([{ at: 1, value: 12 }, { at: 2, value: 140 }])).toEqual([...Array(34).fill(undefined), 12, 100]);
  const full = cpuBars(Array.from({ length: 40 }, (_, i) => ({ at: i, value: i })));
  expect(full).toHaveLength(36);
  expect([full[0], full[35]]).toEqual([4, 39]);
});

// Owner's mock: the disk tile says what is free, in Finder's decimal units; memory reads in binary units. Defects: used
// space shown as free, a meter tone off Minicode's 80/90 thresholds, or a GPU without a reading given a made-up share.
test('meter tiles put GPUs first and say how much disk is free', () => {
  const meters = machineMeters({ cpu: { usagePercent: 25, model: 'Synthetic CPU', cores: 8 }, memory: { usedBytes: 18.2 * 1024 ** 3, totalBytes: 24 * 1024 ** 3 }, disk: { usedBytes: 900e9, totalBytes: 994.6e9 }, gpus: [{ name: 'Synthetic GPU', usagePercent: 80 }, { name: 'Idle GPU' }] });
  expect(meters.map(({ label, foot, tone }) => [label, foot, tone])).toEqual([
    ['GPU', 'Synthetic GPU', 'warm'], ['GPU', 'Idle GPU', 'normal'], ['Memory', '18.2 GB of 24 GB', 'normal'], ['Disk', '94.6 GB free of 994.6 GB', 'hot'],
  ]);
  expect(meters[1].percent).toBeUndefined();
});

// Defects: a remote machine's failure offering This Mac's Start, a start under way still offering Start, a Start that does
// nothing while a Stop, Restart or Update runs, a failed start losing the service's words, or a conversation that was
// starting flashing "offline" while it reconnects.
const stopped = { reason: 'stopped', message: 'The shared service is stopped. Choose Start to resume it.' };
test.each([
  ['stopped', { failure: stopped }, { kind: 'stopped', action: 'Start' }],
  ['not installed', { failure: { reason: 'not_installed', message: '' } }, { kind: 'setup', action: 'Install and Start' }],
  ['service failed', { failure: { reason: 'start_failed', message: 'Exited with code 1 during startup.' } }, { kind: 'failed', detail: 'Exited with code 1 during startup.', action: 'Try again' }],
  ['start refused', { failure: stopped, local: { error: 'launchctl refused', running: false } }, { kind: 'failed', detail: 'launchctl refused', action: 'Try again' }],
  ['starting', { failure: stopped, local: { busy: 'starting', running: false } }, { kind: 'starting', action: undefined }],
  ['up, status behind', { failure: stopped, local: { running: true } }, { kind: 'starting' }],
  ['restarting', { failure: stopped, local: { busy: 'restarting', running: false } }, { kind: 'starting', action: undefined }],
  ['stopping', { failure: stopped, local: { busy: 'stopping', running: false } }, { kind: 'stopped', action: undefined }],
  ['remote revoked', { failure: { reason: 'revoked', message: 'Atlas revoked this device' }, local: { busy: 'starting', running: true } }, { kind: 'offline', title: 'Atlas revoked this device', action: undefined }],
  ['older app', { failure: { reason: 'app_outdated', message: '' } }, { kind: 'outdated', action: undefined }],
  ['offline', { offline: true }, { kind: 'offline', title: 'Conversation offline' }],
  ['reconnecting after Start', { offline: true, waiting: true }, { kind: 'starting' }],
] as const)('island: %s', (_, read, expected) => {
  expect({ action: undefined, ...machineIsland({ offline: false, waiting: false, ...read }) }).toMatchObject(expected);
});
test('a live conversation shows no island', () => {
  expect(machineIsland({ offline: false, waiting: true, local: { running: true } })).toBeUndefined();
});

// R12: no history before open, one point per stats update, a rolling three-minute bound.
test('keeps at most 90 samples and expires old samples even after delayed updates', () => {
  let samples: { at: number; value: number }[] = [];
  for (let i = 0; i < 92; i++) samples = appendCpuSample(samples, { at: i * 2000, value: i });
  expect(samples).toHaveLength(90);
  expect(samples[0]).toEqual({ at: 4000, value: 2 });
  expect(appendCpuSample(samples, { at: 400_000, value: 15 })).toEqual([{ at: 400_000, value: 15 }]);
});

// Backend D241: a device-bound connection may edit only its own device; this Mac's own daemon may edit any.
test('only this device, or any device on this Mac, can be edited', () => {
  const device = (deviceId: string): DeviceView => ({ deviceId, name: deviceId, kind: 'desktop', app: 'minibot', createdAt: 0, lastSeenAt: 0 });
  expect(canRenameDevice(false, 'this-device', device('this-device'))).toBe(true);
  expect(canRenameDevice(false, 'this-device', device('other'))).toBe(false);
  expect(canRenameDevice(true, undefined, device('other'))).toBe(true);
});

const BUILD = { buildId: '0.1.0', version: '0.1.0', protocol: 1 };
// desktop-service lifecycle.rs: its candidate text, also reported as the service's detail when the service has none.
const KEPT = 'Bundled build is Older; the installed runtime is kept. Automatic replacement requires a strictly newer stamped build.';
const info = (candidate: string, state: string, detail?: string, own?: string) => ({ installed: true, state: { state, detail: own ?? detail }, candidate, detail, installedBuild: BUILD, candidateBuild: BUILD });
// Defects: the service's own words never show (audit M1); the shell's candidate text reads as a refusal; a fresh
// install or a development host, with no pair of builds, reads as an update.
test.each([
  ['pending, naming its work', info('newer', 'update_pending', undefined, 'running work holds the update: 1 session (review)'), undefined, { kind: 'update-ready', waiting: true }],
  ['pending, its words not yet read', info('newer', 'update_pending'), undefined, { kind: 'update-ready', waiting: true }],
  ['pending, with other words', info('newer', 'update_pending', undefined, 'Stop was asked for, but the daemon is still running.'), undefined, { kind: 'update-failed', detail: 'Stop was asked for, but the daemon is still running.' }],
  ['newer and running', info('newer', 'running'), undefined, { kind: 'update-ready' }],
  ['unordered', info('unordered', 'running', KEPT.replace('Older', 'Unordered')), undefined, { kind: 'update-available' }],
  ['older', info('older', 'running', KEPT), undefined, { kind: 'app-outdated' }],
  ['refused as app_outdated', undefined, 'app_outdated', { kind: 'app-outdated' }],
  ['refused by the backend', info('newer', 'running', undefined, 'schema_changed: nothing was installed'), undefined, { kind: 'update-failed', detail: 'schema_changed: nothing was installed' }],
  ['current', info('same', 'running'), undefined, undefined],
  ['stuck after a Stop, with nothing to install', info('same', 'running', undefined, 'Stop was asked for, but the daemon is still running.'), undefined, undefined],
  ['refused while stopped', info('unordered', 'stopped', KEPT.replace('Older', 'Unordered'), 'schema_changed: nothing was installed'), undefined, { kind: 'update-failed', detail: 'schema_changed: nothing was installed' }],
  ['failed, whose fault the connection shows', info('same', 'failed', undefined, 'port 3785 is already in use'), undefined, undefined],
  ['without an installed build', { ...info('unordered', 'running'), installedBuild: null }, undefined, undefined],
] as const)('This Mac %s', (_, local, refusal, notice) => {
  expect(machineNotice(machineService(local), refusal)).toEqual(notice);
});

// Defects: an idle click forcing, so work started just before it stops unasked; a confirmed-only build sent unforced, which
// installs nothing; a stopped service sent unforced, also nothing; unread work treated as idle; counts lost from the question.
const up = { installed: true, state: 'running', candidate: 'newer' };
test.each([
  ['idle', up, { total: 0 }, { force: false, confirm: false }],
  ['work running', { ...up, state: 'update_pending' }, { total: 3, kinds: { session: 2, terminal: 1 } }, { force: true, confirm: true, stops: '2 sessions, 1 terminal' }],
  ['up, work unread', up, null, { force: true, confirm: true, stops: 'any running work' }],
  ['idle, unordered', { ...up, candidate: 'unordered' }, { total: 0 }, { force: true, confirm: true }],
  ['idle, another protocol', { ...up, protocolChanges: true }, { total: 0 }, { force: true, confirm: true }],
  ['idle, refused before', { ...up, compared: true, detail: 'schema_changed: nothing was installed' }, { total: 0 }, { force: true, confirm: true }],
  ['idle, held words gone stale', { ...up, compared: true, state: 'update_pending', detail: 'running work holds the update: 1 session' }, { total: 0 }, { force: false, confirm: false }],
  ['stopped', { ...up, state: 'stopped' }, null, { force: true, confirm: false }],
] as const)('Update plan: %s', (_, service, running, plan) => {
  expect(machineUpdatePlan(service, running)).toEqual(plan);
});

// Defects: an update on a stopped service hiding that it's stopped, or a refusal losing the backend's words.
test.each([
  [{ kind: 'update-ready', waiting: true }, 'running', 'Update ready, waiting for running work'],
  [{ kind: 'update-ready' }, 'running', 'Update ready'],
  [{ kind: 'update-ready' }, 'stopped', 'Stopped · Update ready'],
  [{ kind: 'update-failed', detail: 'schema_changed: nothing was installed' }, 'running', 'Update not installed: schema_changed: nothing was installed'],
] as const)('pill line for %j on a %s service', (notice, state, line) => {
  expect(machineNoticeLine(notice, { installed: true, state })).toBe(line);
});
