import { useEffect, useState, useSyncExternalStore } from 'react';
import { createPhoneAlerts, createPush, holdTap, type PhoneAlerts, type PhoneAlertsState, type PushSessionTarget, type PushTapTarget } from '@minicode/platform-native';
import { createPushOverview, type MachineAccess } from '@minicode/client';
import { ALL_ALERTS, pushRow, type AlertKey, type ConnectionState, type PushRow } from '@minicode/core';
import { host } from '@minicode/host';
import { AppState } from 'react-native';
import { machineConnection, machineStatus, machineSubscribe, onMachineConnections, onMachineStatus } from '../app/hostRuntime';
import { machineCredentials, savedMachines, useSavedMachines } from './machineList';
import { rowMachineState, useMachines } from './machines';
import { prefsSnapshot, subscribePrefs, updatePrefs } from './prefs';
import { connectionStatusKind, displayName } from '@minicode/core';

const rowStatusKind = (row: ConnectionState | undefined) => row && connectionStatusKind(row);
const machineAccess: MachineAccess = { status: machineStatus, subscribeStatus: onMachineStatus, subscribe: machineSubscribe };
const pairedTargets = () => savedMachines().filter(machine => machine.state === 'paired').map(({ environmentId, name }) => ({ environmentId, name }));
const pairedKey = () => pairedTargets().map(target => target.environmentId).join('\n');

const tap = holdTap();
let running: { alerts: PhoneAlerts; stop(): void } | undefined;
const listeners = new Set<() => void>();
const OFF: PhoneAlertsState = { alerts: ALL_ALERTS, permission: undefined, busy: false, refused: [] };

/** This iPhone's Notifications page's state for as long as the app runs. `isVisible`: whether that session is on screen now. */
export function startPhoneAlerts({ isVisible }: { isVisible(target: PushSessionTarget): boolean }) {
  if (running) return;
  const push = createPush({ onTap: tap.deliver, isVisible });
  const alerts = createPhoneAlerts({
    push, host, machines: machineAccess, listTargets: pairedTargets, appState: AppState,
    toggles: {
      read: () => prefsSnapshot().prefs.alerts,
      write(alerts) { if (!updatePrefs({ alerts })) throw new Error(prefsSnapshot().error ?? 'the settings file refused it'); },
    },
  });
  let key = pairedKey();
  const stopPrefs = subscribePrefs(() => { const next = pairedKey(); if (next !== key) { key = next; alerts.sync(); } });
  const stopAlerts = alerts.subscribe(() => { for (const listener of [...listeners]) listener(); });
  running = { alerts, stop() { stopPrefs(); stopAlerts(); alerts.dispose(); push.dispose(); } };
  for (const listener of [...listeners]) listener();
}
export function closePhoneAlerts() { running?.stop(); running = undefined; }
/** Runs once the navigator can take it; a tap that came first, as at a cold start, runs now and only now. */
export function routePushTaps(route: (target: PushTapTarget) => void) { return tap.ready(route); }

const subscribe = (fn: () => void) => { listeners.add(fn); return () => { listeners.delete(fn); }; };
const snapshot = () => running?.alerts.getSnapshot() ?? OFF;
export function setAlertToggle(key: AlertKey, on: boolean) { void running?.alerts.setToggle(key, on); }
export function manageNotifications() { return running?.alerts.manage() ?? Promise.resolve('done' as const); }
export function usePhoneAlerts(): PhoneAlertsState { return useSyncExternalStore(subscribe, snapshot); }

/** The paired machines' phone alerts while a screen is mounted; it drops its subscriptions with the screen. */
function usePushOverview() {
  const [overview] = useState(() => createPushOverview(host, machineAccess, pairedTargets));
  const key = pairedKey();
  useEffect(() => { overview.sync(); }, [overview, key]);
  useEffect(() => () => overview.dispose(), [overview]);
  return { overview, state: useSyncExternalStore(overview.subscribe, overview.getSnapshot) };
}

export type PushMachineRow = PushRow & { environmentId: string; name: string };
const shownKinds = () => savedMachines().filter(machine => machine.state === 'paired').map(machine => rowStatusKind(rowMachineState(machine, machineConnection(machine.environmentId))) ?? '').join('\n');
/** Every paired machine as the Notifications page and its Settings row show it, with the switch of the machine a row names. */
export function usePushRows() {
  const saved = useSavedMachines(), environments = useMachines(), { refused } = usePhoneAlerts();
  useSyncExternalStore(onMachineConnections, shownKinds);
  const paired = saved.filter(machine => machine.state === 'paired');
  const { overview, state } = usePushOverview();
  const devices = machineCredentials();
  const rows: PushMachineRow[] = paired.map(machine => {
    const { environmentId } = machine, held = state[environmentId], environment = environments.find(item => item.environmentId === environmentId);
    const name = environment ? displayName(environment) : machine.name, deviceId = devices.find(device => device.environmentId === environmentId)?.deviceId;
    return { environmentId, name, ...pushRow({
      name, status: rowStatusKind(rowMachineState(machine, machineConnection(environmentId))), on: held?.on, problem: held?.problem,
      refused: refused.find(failure => failure.environmentId === environmentId)?.message,
      lastError: held?.phones?.find(phone => phone.deviceId === deviceId)?.lastError,
    }) };
  });
  return { rows, turnOn: (environmentId: string) => { void overview.setOn(environmentId, true); } };
}
