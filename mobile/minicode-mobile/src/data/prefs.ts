import { useSyncExternalStore } from 'react';
import { File, Paths } from 'expo-file-system';
import { APPEARANCE_DOCUMENT, deviceNameProblem, MACHINE_ICONS, type MachineIconName, type MachineEvent, ALL_ALERTS, parseAlertToggles, type AlertToggles } from '@minicode/core';
import { DEFAULT_APPEARANCE, type Appearance } from '@minicode/theme';
import type { SavedMachine } from './machineList';
import { DEFAULT_ORB_FAMILY, ORB_FAMILIES, type OrbFamily } from '../orb/family';

export type HomeView = 'projects' | 'priority';
export type ChatBackground = { kind: 'none' | 'mascots' | 'photo'; strength: number; photo?: string };
/** The checkout a new session on any machine starts in; its model and access come from the machine (root D13, D251). */
export type NewSessionDefaults = { checkout: 'current' | 'worktree' };
/**
 * This iPhone's own name and icon (backend D241): what it pairs with and what its machines list.
 * `updatedAt` is when either last changed, here or on a machine, in ms; 0 before any change. The
 * newer copy wins between the phone and each machine (D252).
 */
export type DeviceIdentity = { name: string; icon?: MachineIconName; updatedAt: number };
/** What a message sent while a turn runs does: joins it or waits for it (root D14). */
export type FollowUp = 'steer' | 'queue';
/** The chat corner the agents bubble rests in: under the header, or above the composer. */
export type BubbleAnchor = 'top-left' | 'top-right' | 'bottom-left' | 'bottom-right';
const BUBBLE_ANCHORS: readonly unknown[] = ['top-left', 'top-right', 'bottom-left', 'bottom-right'] satisfies BubbleAnchor[];
/** Phone-local preferences (D08); `machines` is this iPhone's machine list (root D21), in the order they were added. */
export type Prefs = {
  homeView: HomeView;
  groupAcrossMachines: boolean;
  machines: readonly SavedMachine[];
  /** The theme tint (root D17). */
  appearance: Appearance;
  chatBackground: ChatBackground;
  /** Settings › Composer › While it works; every send and queued message from this iPhone carries it. */
  followUp: FollowUp;
  undoSend: boolean;
  /** Settings › Projects › Show hidden folders: Add a project lists folders whose name starts with a dot. */
  showHiddenFolders: boolean;
  newSession: NewSessionDefaults;
  /** Where the chat's agents bubble rests, one corner for every session. */
  agentBubble: BubbleAnchor;
  /** Settings › This iPhone. */
  device: DeviceIdentity;
  /** Settings › Notifications: what alerts this iPhone. */
  alerts: AlertToggles;
  orbStyle: OrbFamily;
  questionView: 'one' | 'list';
};
export type PrefsState = { prefs: Prefs; error?: string };

/** A new session's checkout until Settings › Composer sets it. */
export const NEW_SESSION_FALLBACK: NewSessionDefaults = { checkout: 'current' };

export const DEFAULT_PREFS: Prefs = {
  groupAcrossMachines: true,
  homeView: 'projects', machines: [], appearance: DEFAULT_APPEARANCE, chatBackground: { kind: 'none', strength: 22 },
  followUp: 'steer', undoSend: true, showHiddenFolders: false, newSession: NEW_SESSION_FALLBACK, agentBubble: 'top-left', device: { name: 'Minicode iPhone', updatedAt: 0 }, alerts: ALL_ALERTS, orbStyle: DEFAULT_ORB_FAMILY, questionView: 'one',
};

type Slot = 'a' | 'b';
type Committed = { slot?: Slot; seq: number; prefs: Prefs };

function isObject(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === 'object' && !Array.isArray(value);
}
function isString(value: unknown): value is string { return typeof value === 'string'; }
function machineEvent(value: unknown): MachineEvent | undefined {
  if (!isObject(value) || typeof value.at !== 'number' || !Number.isFinite(value.at)) return undefined;
  if (value.event !== 'paired' && value.event !== 'disconnected' && value.event !== 'accessEnded') return undefined;
  if (value.actor !== undefined && value.actor !== 'this' && value.actor !== 'machine') return undefined;
  return { event: value.event, ...(value.actor === undefined ? {} : { actor: value.actor }), at: value.at };
}
function savedMachine(value: unknown): SavedMachine | undefined {
  if (!isObject(value) || !isString(value.environmentId) || !isString(value.baseUrl) || !isString(value.name)) return undefined;
  if (value.state !== 'paired' && value.state !== 'disconnecting' && value.state !== 'disconnected') return undefined;
  const history = Array.isArray(value.history) ? value.history.flatMap(item => machineEvent(item) ?? []) : [];
  return {
    environmentId: value.environmentId, baseUrl: value.baseUrl, name: value.name, state: value.state, history,
    ...(isString(value.icon) ? { icon: value.icon } : {}), ...(isString(value.system) ? { system: value.system } : {}),
    ...(isString(value.lastAddFolder) ? { lastAddFolder: value.lastAddFolder } : {}),
  };
}

/** Keeps each well-formed field and falls back to its default otherwise. */
function sanitize(raw: Record<string, unknown>): Prefs {
  const prefs: Prefs = { ...DEFAULT_PREFS };
  if (raw.homeView === 'projects' || raw.homeView === 'priority') prefs.homeView = raw.homeView;
  if (typeof raw.groupAcrossMachines === 'boolean') prefs.groupAcrossMachines = raw.groupAcrossMachines;
  if (Array.isArray(raw.machines)) {
    const seen = new Set<string>();
    prefs.machines = raw.machines.flatMap(item => {
      const machine = savedMachine(item);
      if (!machine || seen.has(machine.environmentId)) return [];
      seen.add(machine.environmentId);
      return [machine];
    });
  }
  prefs.appearance = APPEARANCE_DOCUMENT.parse(raw.appearance) ?? DEFAULT_APPEARANCE;
  const background = raw.chatBackground;
  if (isObject(background) && (background.kind === 'none' || background.kind === 'mascots' || background.kind === 'photo') && typeof background.strength === 'number' && Number.isFinite(background.strength)) {
    prefs.chatBackground = { kind: background.kind, strength: background.strength, ...(isString(background.photo) ? { photo: background.photo } : {}) };
  }
  if (raw.followUp === 'steer' || raw.followUp === 'queue') prefs.followUp = raw.followUp;
  if (typeof raw.undoSend === 'boolean') prefs.undoSend = raw.undoSend;
  if (typeof raw.showHiddenFolders === 'boolean') prefs.showHiddenFolders = raw.showHiddenFolders;
  const created = raw.newSession;
  if (isObject(created) && (created.checkout === 'current' || created.checkout === 'worktree')) {
    prefs.newSession = { checkout: created.checkout };
  }
  if (BUBBLE_ANCHORS.includes(raw.agentBubble)) prefs.agentBubble = raw.agentBubble as BubbleAnchor;
  const device = raw.device;
  if (isObject(device) && isString(device.name) && !deviceNameProblem(device.name)) {
    const icon = (MACHINE_ICONS as readonly unknown[]).includes(device.icon) ? device.icon as MachineIconName : undefined;
    const updatedAt = typeof device.updatedAt === 'number' && Number.isFinite(device.updatedAt) ? device.updatedAt : 0;
    prefs.device = { name: device.name.trim(), ...(icon ? { icon } : {}), updatedAt };
  }
  prefs.alerts = parseAlertToggles(raw.alerts);
  if ((ORB_FAMILIES as readonly unknown[]).includes(raw.orbStyle)) prefs.orbStyle = raw.orbStyle as OrbFamily;
  if (raw.questionView === 'one' || raw.questionView === 'list') prefs.questionView = raw.questionView;
  return prefs;
}

/**
 * Takes the name and icon a machine keeps for this iPhone when they are newer than the phone's
 * (`welcome.device`, D252), as after a rename made on that machine; the phone's next hello to each
 * other machine carries them there. A name this phone would refuse, or an older copy, changes nothing.
 */
export function adoptDeviceIdentity(remote: { name: string; icon?: string | null; updatedAt?: number }) {
  const local = prefsSnapshot().prefs.device;
  const updatedAt = remote.updatedAt ?? 0;
  if (updatedAt <= local.updatedAt || deviceNameProblem(remote.name)) return;
  const icon = (MACHINE_ICONS as readonly unknown[]).includes(remote.icon) ? remote.icon as MachineIconName : undefined;
  updatePrefs({ device: { name: remote.name.trim(), ...(icon ? { icon } : {}), updatedAt } });
}

function slotFile(slot: Slot) { return new File(Paths.document, `prefs-${slot}.json`); }
/** A slot's record, or undefined when it is missing, torn, of another version or unreadable. */
function readSlot(slot: Slot): { seq: number; prefs: Prefs } | undefined {
  try {
    const file = slotFile(slot);
    if (!file.exists) return undefined;
    const raw: unknown = JSON.parse(file.textSync());
    if (!isObject(raw) || raw.v !== 1 || typeof raw.seq !== 'number' || !Number.isSafeInteger(raw.seq) || raw.seq < 1) return undefined;
    return { seq: raw.seq, prefs: sanitize(raw) };
  } catch { return undefined; }
}

let committed: Committed = { seq: 0, prefs: DEFAULT_PREFS };
let state: PrefsState = { prefs: DEFAULT_PREFS };
let unreadable = false;
const listeners = new Set<() => void>();
function publish(next: PrefsState) { state = next; for (const listener of listeners) listener(); }

/**
 * Reads both slots synchronously and adopts the valid record with the higher `seq`; with none,
 * the defaults. Called once before the first render.
 */
export function loadPrefsSync(): Prefs {
  const a = readSlot('a'), b = readSlot('b');
  committed = a && (!b || a.seq > b.seq) ? { slot: 'a', ...a } : b ? { slot: 'b', ...b } : { seq: 0, prefs: DEFAULT_PREFS };
  unreadable = !a && !b && (slotExists('a') || slotExists('b'));
  publish({ prefs: committed.prefs });
  return committed.prefs;
}
function slotExists(slot: Slot): boolean {
  try { return slotFile(slot).exists; } catch { return true; }
}
export function savedPrefsUnreadable(): boolean { return unreadable; }

export function prefsSnapshot(): PrefsState { return state; }
export function subscribePrefs(listener: () => void): () => void { listeners.add(listener); return () => { listeners.delete(listener); }; }
export function usePrefs(): PrefsState { return useSyncExternalStore(subscribePrefs, prefsSnapshot); }

/**
 * Writes the merged record to the slot that does not hold the committed one, reads it back, and
 * only then adopts and publishes it. The committed slot is never deleted or overwritten, so an
 * interrupted write restarts into the previous values. On failure the old values stay published
 * with an error. Writes are synchronous, so calls apply in order.
 */
export function updatePrefs(patch: Partial<Prefs> | ((prefs: Prefs) => Partial<Prefs>)): boolean {
  const change = typeof patch === 'function' ? patch(state.prefs) : patch;
  const result = checkpointPrefs(change);
  if (result !== true) {
    publish({ prefs: state.prefs, error: result });
    return false;
  }
  publish({ prefs: { ...state.prefs, ...change } });
  return true;
}

/** Saves without notifying readers or changing their applied values. Failures belong to the editor. */
export function checkpointPrefs(patch: Partial<Prefs>): true | string {
  const next: Prefs = { ...committed.prefs, ...patch };
  const slot: Slot = committed.slot === 'a' ? 'b' : 'a';
  const seq = committed.seq + 1;
  const text = JSON.stringify({ v: 1, seq, ...next });
  try {
    const file = slotFile(slot);
    file.write(text);
    if (file.textSync() !== text) throw new Error('the saved file did not read back intact');
  } catch (error) {
    return `Couldn't save settings: ${error instanceof Error ? error.message : String(error)}`;
  }
  committed = { slot, seq, prefs: next };
  return true;
}

/** Applies just the editor's saved fields, in one notification, without another file write. */
export function applyPrefsCheckpoint(keys: readonly (keyof Prefs)[]): void {
  const change = Object.fromEntries(keys.map(key => [key, committed.prefs[key]]));
  if (keys.every(key => state.prefs[key] === committed.prefs[key])) return;
  publish({ prefs: { ...state.prefs, ...change } });
}
