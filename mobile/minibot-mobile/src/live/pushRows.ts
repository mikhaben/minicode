import { useCallback, useSyncExternalStore } from 'react';
import { ALL_ALERTS, connectionStatusKind, machineStatusKind, rowDaemonState, type MachineStatusKind } from '@minicode/core';
import { usePushOverview } from '@minicode/client/react';
import type { PhoneAlertsState } from '@minicode/platform-native';
import { useRuntime } from './runtime';

const OFF: PhoneAlertsState = { alerts: ALL_ALERTS, permission: undefined, busy: false, refused: [] };
const noAlerts = () => () => {};
export function usePhoneAlerts(): PhoneAlertsState {
  const { alerts } = useRuntime();
  return useSyncExternalStore(alerts?.subscribe ?? noAlerts, alerts?.getSnapshot ?? (() => OFF));
}

/** Every paired machine as the Notifications page and its Settings row show it. */
export function usePushMachines() {
  const { host, machines, machineList, connection, deviceId } = useRuntime(), { refused } = usePhoneAlerts();
  const saved = useSyncExternalStore(machineList.subscribe, machineList.getSnapshot).machines.filter(machine => machine.state === 'paired');
  const key = saved.map(machine => machine.environmentId).join('\n');
  const kindOf = useCallback((environmentId: string): MachineStatusKind | undefined => {
    if (!connection) return machineStatusKind({ status: machines.status(environmentId) });
    const live = connection(environmentId);
    const row = live && rowDaemonState(live);
    return row && connectionStatusKind(row);
  }, [connection, machines]);
  const subscribe = useCallback((fn: () => void) => {
    const stops = [machineList.subscribe(fn), ...key ? key.split('\n').map(environmentId => machines.subscribeStatus(environmentId, () => fn())) : []];
    return () => { for (const stop of stops) stop(); };
  }, [key, machineList, machines]);
  useSyncExternalStore(subscribe, () => key ? key.split('\n').map(environmentId => kindOf(environmentId) ?? '').join('\n') : '');
  const { overview, state } = usePushOverview(host, machines, saved);
  const rows = saved.map(machine => {
    const held = state[machine.environmentId], self = deviceId?.(machine.environmentId);
    return { machine, name: machine.name, status: kindOf(machine.environmentId), on: held?.on, problem: held?.problem,
      refused: refused.find(failure => failure.environmentId === machine.environmentId)?.message,
      lastError: held?.phones?.find(phone => phone.deviceId === self)?.lastError };
  });
  return { rows, turnOn: (environmentId: string) => { void overview?.setOn(environmentId, true); } };
}
