import { Platform } from 'react-native';
import { File, Paths } from 'expo-file-system';
import * as SecureStore from 'expo-secure-store';
import * as Crypto from 'expo-crypto';
import { createCredentialRepository, type SecureStorage } from '@minicode/platform-native';
import { MACHINE_KEY, parseThemeMode, type MachinePreference, type ThemeMode } from '@minicode/minibot';
import { adoptDeviceIdentity, editDeviceIdentity, type MachineEvent, type MachineIdentityChange , ALL_ALERTS, parseAlertToggles, type AlertToggles } from '@minicode/core';
import type { DeviceIdentity } from '@minicode/protocol';

/** `history` is this phone's own events with the machine, newest first. */
export type SavedMachine = { environmentId: string; baseUrl: string; name: string; icon?: string; state: 'paired' | 'disconnected'; history: readonly MachineEvent[] };
/** `theme` and `showModelPicker`: this phone's Appearance choices. `alerts`: what alerts this phone, on all its machines. */
export type Preferences = { device: DeviceIdentity; machines: readonly SavedMachine[]; machine: string | null; showModelPicker: boolean; theme: ThemeMode; alerts: AlertToggles };
export type PreferenceFiles = { read(name: string): string | null; write(name: string, value: string): void };
const files: PreferenceFiles = {
  read(name) { const file = new File(Paths.document, name); return file.exists ? file.textSync() : null; },
  write(name, value) { new File(Paths.document, name).write(value); },
};
const defaults: Preferences = { device: { name: Platform.OS === 'android' ? 'Mini Android' : 'Mini iPhone', updatedAt: 0 }, machines: [], machine: null, showModelPicker: true, theme: 'system', alerts: ALL_ALERTS };
function object(value: unknown): value is Record<string, unknown> { return !!value && typeof value === 'object' && !Array.isArray(value); }
function event(value: unknown): value is MachineEvent {
  return object(value) && typeof value.at === 'number' && (value.event === 'paired' || value.event === 'disconnected' || value.event === 'accessEnded') && (value.actor === undefined || value.actor === 'this' || value.actor === 'machine');
}
function parse(raw: string): { seq: number; value: Preferences } {
  const value: unknown = JSON.parse(raw);
  if (!object(value) || value.v !== 1 || !Number.isSafeInteger(value.seq) || (value.seq as number) < 1 || !object(value.device) || typeof value.device.name !== 'string' || !Array.isArray(value.machines)) throw new Error('Invalid MiniBot preferences');
  const machines: SavedMachine[] = value.machines.map((machine: unknown) => {
    if (!object(machine) || typeof machine.environmentId !== 'string' || typeof machine.baseUrl !== 'string' || typeof machine.name !== 'string' || (machine.state !== 'paired' && machine.state !== 'disconnected')) throw new Error('Invalid MiniBot machine');
    return { environmentId: machine.environmentId, baseUrl: machine.baseUrl, name: machine.name, state: machine.state, ...(typeof machine.icon === 'string' ? { icon: machine.icon } : {}), history: Array.isArray(machine.history) ? machine.history.filter(event) : [] };
  });
  const machine = value[MACHINE_KEY] ?? null;
  if (machine !== null && typeof machine !== 'string') throw new Error('Invalid MiniBot machine choice');
  return { seq: value.seq as number, value: { device: { name: value.device.name, ...(typeof value.device.icon === 'string' ? { icon: value.device.icon } : {}), ...(typeof value.device.updatedAt === 'number' ? { updatedAt: value.device.updatedAt } : {}) }, machines,
    machine, showModelPicker: value.showModelPicker !== false, theme: parseThemeMode(value.theme), alerts: parseAlertToggles(value.alerts) } };
}
export function createMinibotPreferences(options: { files?: PreferenceFiles; secureStorage?: SecureStorage; randomBytes?: () => Uint8Array } = {}) {
  const storage = options.files ?? files;
  const credentials = createCredentialRepository({ namespace: 'minibot', storage: options.secureStorage ?? SecureStore, randomBytes: options.randomBytes ?? (() => Crypto.getRandomBytes(16)) });
  let committed: { slot?: 'a' | 'b'; seq: number; value: Preferences } = { seq: 0, value: defaults };
  let state: { value: Preferences; error?: string } = { value: defaults };
  const listeners = new Set<() => void>();
  const publish = () => { for (const listener of [...listeners]) listener(); };
  const name = (slot: 'a' | 'b') => `minibot-preferences-${slot}.json`;
  function load() {
    const valid: { slot: 'a' | 'b'; seq: number; value: Preferences }[] = [];
    let failure: unknown;
    for (const slot of ['a', 'b'] as const) {
      try { const raw = storage.read(name(slot)); if (raw !== null) valid.push({ slot, ...parse(raw) }); }
      catch (error) { failure = error; }
    }
    valid.sort((a, b) => b.seq - a.seq);
    if (valid[0]) { committed = valid[0]; state = { value: committed.value }; }
    else if (failure) { state = { value: committed.value, error: String(failure instanceof Error ? failure.message : failure) }; }
    else { committed = { seq: 0, value: defaults }; state = { value: defaults }; }
    publish();
    if (state.error) throw new Error(state.error);
  }
  function update(change: Partial<Preferences>) {
    // The committed slot survives a torn write until the other slot reads back intact.
    const value = { ...committed.value, ...change }, seq = committed.seq + 1, slot = committed.slot === 'a' ? 'b' : 'a';
    const text = JSON.stringify({ v: 1, seq, device: value.device, machines: value.machines, [MACHINE_KEY]: value.machine, showModelPicker: value.showModelPicker, theme: value.theme, alerts: value.alerts });
    try { storage.write(name(slot), text); if (storage.read(name(slot)) !== text) throw new Error('Saved preferences did not read back intact'); }
    catch (error) { state = { value: committed.value, error: String(error instanceof Error ? error.message : error) }; publish(); throw error; }
    committed = { slot, seq, value }; state = { value }; publish();
  }
  const notifications = { read: () => state.value.alerts, write(alerts: AlertToggles) { update({ alerts }); } };
  const machine: MachinePreference = { read: async () => state.value.machine, write: async machine => update({ machine }) };
  return { credentials, machine, notifications, load, update, getSnapshot: () => state,
    theme: { read: () => state.value.theme, write(theme: ThemeMode) { update({ theme }); }, subscribe(fn: () => void) { listeners.add(fn); return () => { listeners.delete(fn); }; } },
    modelPicker: { shown: () => state.value.showModelPicker, set(showModelPicker: boolean) { update({ showModelPicker }); }, subscribe(fn: () => void) { listeners.add(fn); return () => { listeners.delete(fn); }; } },
    subscribe(fn: () => void) { listeners.add(fn); return () => { listeners.delete(fn); }; },
    identity: { read: () => state.value.device, adopt(remote: DeviceIdentity) {
      const next = adoptDeviceIdentity(state.value.device, remote);
      if (!next) return;
      try { update({ device: next }); } catch { return; }
    },
    /** Stores the edit here before any machine hears of it; throws why the name would be refused or the save failed. */
    save(change: MachineIdentityChange, now = Date.now()) { const device = editDeviceIdentity(state.value.device, change, now); update({ device }); return device; } },
  };
}
export type MinibotPreferences = ReturnType<typeof createMinibotPreferences>;
