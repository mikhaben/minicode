import { useState } from 'react';
import type { StyleProp, ViewStyle } from 'react-native';
import { bannerInfo, offlineCause, type ConnectionState } from '@minicode/core';
import { DEVICE_WORD, UNREACHABLE, useMachineState, type MachineKey } from '../data/machines';
import { Button } from './Button';
import { runBannerAction } from './ConnectionBanner';
import { EmptyState } from './EmptyState';


/** A saved machine's name and state while it cannot answer (offline, disconnected, unpaired or reset), else nothing. */
export function useUnreachable(machine: MachineKey): { name: string; state: ConnectionState } | undefined {
  const view = useMachineState(machine);
  return view && UNREACHABLE.has(view.state.kind) ? view : undefined;
}

/**
 * A page with nothing to show while its machine cannot answer (D91): why, and the banner's action,
 * which stands in for the banner. "Sessions keep running" is said only where the page lists or
 * shows sessions (`sessions`).
 */
export function Unreachable({ machineKey, machineName, state, sessions = false, style }: {
  machineKey: MachineKey; machineName: string; state: ConnectionState; sessions?: boolean; style?: StyleProp<ViewStyle>;
}) {
  // The page's own words replace the banner's "last seen", so the time it appeared is enough.
  const [now] = useState(Date.now);
  const info = bannerInfo(machineName, state, now, { device: DEVICE_WORD });
  if (!info) return null;
  const offline = state.kind === 'offline';
  const cause = offlineCause(machineName, state, { device: DEVICE_WORD });
  const text = cause ? cause.detail : offline ? 'Probably napping. Nudge it awake and tap Retry.' : state.kind === 'disconnected' && !sessions ? undefined : info.detail;
  const title = cause?.title ?? (offline ? `${machineName} isn’t answering` : info.title);
  const action = info.action;
  return <EmptyState testID="empty-unreachable" icon="plug" title={title} {...(text ? { text } : {})} style={style}>
    {action && <Button small label={action.label} onPress={() => runBannerAction(action.kind, machineKey)} />}
  </EmptyState>;
}
