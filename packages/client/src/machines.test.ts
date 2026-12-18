import { expect, it, vi } from 'vitest';
import { createMockHost, createManualScheduler } from '@minicode/host/mock';
import type { HostStatus, SubscriptionHandlers } from '@minicode/host';
import type { MachineStats } from '@minicode/protocol';
import { createMachinePanel, pushDeviceIdentity } from './machines';
import { subscribeRecovering } from './subscriptions';
import { valueKey, withValueCache, type SavedValue, type ValueCache } from './caches';
import type { MachineAccess } from './types';

it('device actions target their machine and subscriptions and history belong to the screen', async () => {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: 'agents', environmentId: 'synthetic', scheduler, app: 'minibot', deviceId: 'this-device' });
  scheduler.advance(0);
  const call = vi.spyOn(host, 'call'), closed: string[] = [];
  let status: HostStatus = host.status;
  const watchers = new Set<(status: HostStatus) => void>();
  const machines: MachineAccess = { status: () => status, subscribeStatus: (_env, fn) => { watchers.add(fn); return () => { watchers.delete(fn); }; }, subscribe(topic, params, handlers, env) {
    const subscription = host.subscribe(topic, params, handlers, { env });
    return { ...subscription, close() { closed.push(topic); subscription.close(); } };
  } };
  const panel = createMachinePanel(host, machines, 'synthetic', () => scheduler.now());
  const flush = async () => { scheduler.advance(0); await Promise.resolve(); scheduler.advance(0); };
  await flush();
  expect(panel.getSnapshot().samples).toHaveLength(0);
  scheduler.advance(2000); await flush();
  expect(panel.getSnapshot().samples).toHaveLength(1);
  scheduler.advance(2000); await flush();
  expect(panel.getSnapshot().samples).toHaveLength(2);
  const own = panel.getSnapshot().devices!.find(device => device.deviceId === 'this-device')!;
  const other = panel.getSnapshot().devices!.find(device => device.deviceId !== 'this-device')!;
  await panel.updateDevice('this-device', { name: 'Kitchen' });
  expect(call).toHaveBeenCalledWith('auth.devices.update', { deviceId: 'this-device', name: 'Kitchen' }, { env: 'synthetic' });
  await panel.saveIdentity({ name: 'Kitchen Mac' });
  expect(call).toHaveBeenCalledWith('backend.identity.set', { name: 'Kitchen Mac' }, { env: 'synthetic' });
  await panel.pair({ base: 'https://synthetic.test' });
  expect(call).toHaveBeenCalledWith('auth.pairing.create', { base: 'https://synthetic.test' }, { env: 'synthetic' });
  expect(panel.getSnapshot().pairing?.link).toContain('/pair');
  await panel.revokeDevice(other.deviceId);
  expect(call).toHaveBeenCalledWith('auth.devices.revoke', { deviceId: other.deviceId }, { env: 'synthetic' });
  status = { kind: 'failed', reason: 'disconnected', message: 'Synthetic offline' }; watchers.forEach(fn => fn(status));
  expect(panel.getSnapshot()).toMatchObject({ online: false, stats: undefined, pairing: undefined });
  const count = call.mock.calls.length;
  await panel.updateDevice('this-device', { name: 'Offline edit' });
  expect(call).toHaveBeenCalledTimes(count);
  panel.dispose();
  expect(closed.sort()).toEqual(['auth.devices', 'backend.status', 'monitor.stats']);
  expect(watchers.size).toBe(0);
  status = host.status;
  const reopened = createMachinePanel(host, machines, 'synthetic', () => scheduler.now());
  expect(reopened.getSnapshot().samples).toEqual([]);
  reopened.dispose();
});

// Defect: a blank name reached the daemon as `{name: ""}` (refused) instead of clearing it, and an over-long name was sent unchecked.
it('a blank machine name clears it and an over-long one never reaches the machine', async () => {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: 'demo', scheduler });
  scheduler.advance(0);
  const call = vi.spyOn(host, 'call');
  const machines: MachineAccess = { status: () => host.status, subscribeStatus: () => () => {}, subscribe: (topic, params, handlers, env) => host.subscribe(topic, params, handlers, { env }) };
  const panel = createMachinePanel(host, machines, 'mock-local', scheduler.now);
  await panel.saveIdentity({ name: '   ' });
  expect(call).toHaveBeenCalledWith('backend.identity.set', { clearName: true }, { env: 'mock-local' });
  const count = call.mock.calls.length;
  await panel.saveIdentity({ name: 'x'.repeat(101) });
  expect(call).toHaveBeenCalledTimes(count);
  expect(panel.getSnapshot().error).toContain('name_chars=100, asked for 101');
  panel.dispose();
});

it('Retry reopens a failed recovering stream and keeps its error until that stream sends data', async () => {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: 'demo', scheduler });
  scheduler.advance(0);
  const streams: SubscriptionHandlers<'monitor.stats'>[] = [];
  const machines: MachineAccess = { status: () => host.status, subscribeStatus: () => () => {}, subscribe(topic, params, handlers, env) {
    if (topic !== 'monitor.stats') return host.subscribe(topic, params, handlers, { env });
    return subscribeRecovering({}, handlers as SubscriptionHandlers<'monitor.stats'>, {
      open(_params, sink) { streams.push(sink); return { close() {}, restart() {}, input() {} }; },
    });
  } };
  const panel = createMachinePanel(host, machines, 'mock-local', scheduler.now);
  scheduler.advance(0); await Promise.resolve();
  streams[0].end?.('failed');
  const failure = panel.getSnapshot().error;
  expect(failure).toContain('failed');
  panel.retry();
  expect(streams).toHaveLength(2);
  expect(panel.getSnapshot().error).toBe(failure);
  scheduler.advance(0); await Promise.resolve();
  expect(panel.getSnapshot().error).toBe(failure);
  const stats: MachineStats = { cpu: { model: 'Synthetic CPU', cores: 8, usagePercent: 42 }, memory: { totalBytes: 2, usedBytes: 1 }, gpus: [] };
  streams[1].snapshot(stats, 'new');
  expect(panel.getSnapshot().stats?.cpu.usagePercent).toBe(42);
  expect(panel.getSnapshot().error).toBeUndefined();
  streams[1].end?.('environment_offline');
  expect(panel.getSnapshot()).toMatchObject({ online: false, error: undefined });
  panel.dispose();
});

it('a description refresh does not discard a pairing response in flight', async () => {
  const scheduler = createManualScheduler(), original = createMockHost({ scenario: 'demo', scheduler });
  scheduler.advance(0);
  let finish!: (value: { code: string; expiresAt: number; link: string }) => void;
  const host = Object.create(original) as typeof original;
  host.call = ((method, params, options) => method === 'auth.pairing.create' ? new Promise(resolve => { finish = resolve; }) : original.call(method, params, options)) as typeof original.call;
  const machines: MachineAccess = { status: () => original.status, subscribeStatus: () => () => {}, subscribe: (topic, params, handlers, env) => original.subscribe(topic, params, handlers, { env }) };
  const panel = createMachinePanel(host, machines, 'mock-local', scheduler.now);
  const pairing = panel.pair({ base: 'https://synthetic.test' });
  panel.retry();
  finish({ code: 'synthetic', link: 'https://synthetic.test/pair#code=synthetic', expiresAt: 1000 });
  await pairing;
  expect(panel.getSnapshot().pairing?.link).toBe('https://synthetic.test/pair#code=synthetic');
  panel.dispose();
});

// Root D04 and backend D241: an icon pick sends only the icon, never the shown label as a name; a device edit carries the fields it changed.
it('sends only the changed fields of a machine or device identity', async () => {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: 'demo', scheduler });
  scheduler.advance(0);
  const call = vi.spyOn(host, 'call');
  const machines: MachineAccess = { status: () => host.status, subscribeStatus: () => () => {}, subscribe: (topic, params, handlers, env) => host.subscribe(topic, params, handlers, { env }) };
  const panel = createMachinePanel(host, machines, 'mock-local', scheduler.now);
  expect(await panel.saveIdentity({ icon: 'rocket' })).toBeUndefined();
  expect(call).toHaveBeenCalledWith('backend.identity.set', { icon: 'rocket' }, { env: 'mock-local' });
  await panel.updateDevice('device-1', { icon: 'phone' });
  expect(call).toHaveBeenCalledWith('auth.devices.update', { deviceId: 'device-1', icon: 'phone' }, { env: 'mock-local' });
  const count = call.mock.calls.length;
  expect(await panel.updateDevice('device-1', { name: ' ' })).toContain('blank');
  expect(call).toHaveBeenCalledTimes(count);
  expect(panel.getSnapshot().error).toContain('blank');
  panel.dispose();
});

// Backend D252: each machine keeps its own copy under this device's id there; one machine refusing never holds back the others.
it('pushes this device identity to each machine under its own device id and names each refusal', async () => {
  const call = vi.fn(async (_method: string, params: { deviceId: string }) => { if (params.deviceId === 'on-b') throw new Error('Refused'); return { name: 'Desk' }; });
  const failures = await pushDeviceIdentity({ call: call as never }, [{ environmentId: 'a', deviceId: 'on-a', name: 'Atlas' }, { environmentId: 'b', deviceId: 'on-b', name: 'Boreal' }], { name: 'Desk', icon: 'laptop', updatedAt: 9 });
  expect(call).toHaveBeenCalledWith('auth.devices.update', { deviceId: 'on-a', name: 'Desk', icon: 'laptop' }, expect.objectContaining({ env: 'a' }));
  expect(call).toHaveBeenCalledWith('auth.devices.update', { deviceId: 'on-b', name: 'Desk', icon: 'laptop' }, expect.objectContaining({ env: 'b' }));
  expect(failures).toEqual([{ environmentId: 'b', name: 'Boreal', message: 'Refused' }]);
});

// Defect (review L2): a failed save answered with the panel's first error, so a stale description failure masked the save's own reason.
it('a failed save answers with its own reason, not an older panel error', async () => {
  const scheduler = createManualScheduler(), original = createMockHost({ scenario: 'demo', scheduler });
  scheduler.advance(0);
  const host = Object.create(original) as typeof original;
  host.call = ((method, params, options) => method === 'backend.describe' ? Promise.reject(new Error('Synthetic describe failure'))
    : method === 'backend.identity.set' ? Promise.reject(new Error('Synthetic identity refusal')) : original.call(method, params, options)) as typeof original.call;
  const machines: MachineAccess = { status: () => original.status, subscribeStatus: () => () => {}, subscribe: (topic, params, handlers, env) => original.subscribe(topic, params, handlers, { env }) };
  const panel = createMachinePanel(host, machines, 'mock-local', scheduler.now);
  await Promise.resolve(); await Promise.resolve();
  expect(panel.getSnapshot().error).toBe('Synthetic describe failure');
  expect(await panel.saveIdentity({ name: 'x'.repeat(101) })).toContain('name_chars=100, asked for 101');
  expect(await panel.saveIdentity({ name: 'Kitchen Mac' })).toBe('Synthetic identity refusal');
  expect(await panel.updateDevice('device-1', { name: ' ' })).toContain('blank');
  panel.dispose();
});

it('a panel opened before its machine answers shows the saved description marked saved, describes once, and saves the live one', async () => {
  const scheduler = createManualScheduler(), host = createMockHost({ scenario: 'agents', environmentId: 'synthetic', scheduler, app: 'minibot' });
  scheduler.advance(0);
  const held = new Map<string, unknown>();
  const savedDescription = { ...(await host.call('backend.describe', {})), hostName: 'saved-host' };
  held.set(`synthetic|${valueKey('backend.describe', {})}`, { value: savedDescription, savedAt: 3 });
  const cache: ValueCache = { read: <T>(env: string, key: string) => held.get(`${env}|${key}`) as SavedValue<T> | undefined, write(env, key, saved) { held.set(`${env}|${key}`, saved); }, forget() {}, retainProjects() {} };
  let status: HostStatus = { kind: 'connecting' };
  const watchers = new Set<(status: HostStatus) => void>();
  const plain: MachineAccess = { status: () => status, subscribeStatus: (_env, fn) => { watchers.add(fn); return () => { watchers.delete(fn); }; }, subscribe: (topic, params, handlers, env) => host.subscribe(topic, params, handlers, { env }) };
  const call = vi.spyOn(host, 'read');
  const panel = createMachinePanel(host, withValueCache(plain, (method, params, options) => host.read(method, params, options), cache), 'synthetic', () => scheduler.now());
  expect(panel.getSnapshot()).toMatchObject({ online: false, description: { hostName: 'saved-host' }, descriptionSavedAt: 3 });
  status = host.status;
  for (const watcher of watchers) watcher(status);
  for (let round = 0; round < 6; round++) { scheduler.advance(0); await Promise.resolve(); }
  expect(call.mock.calls.filter(([method]) => method === 'backend.describe')).toHaveLength(1);
  expect(panel.getSnapshot().description?.hostName).not.toBe('saved-host');
  expect(panel.getSnapshot().descriptionSavedAt).toBeUndefined();
  expect((held.get(`synthetic|${valueKey('backend.describe', {})}`) as SavedValue<{ hostName: string }>).value.hostName).toBe(panel.getSnapshot().description!.hostName);
  panel.dispose();
});
