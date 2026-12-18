import { useContext, useMemo, useSyncExternalStore } from 'react';
import { Platform } from 'react-native';
import { NavigationContext } from '@react-navigation/native';
import { bannerInfo, type BannerAction, type BannerInfo } from '@minicode/core';
import { createScreenDeclarations, floatingBanners, useCalmNotice, useMachineBanners, useNow, useScreenDeclaration } from '@minicode/ui-native';
import { useConnectionState, useMachineStates, useRuntime } from './runtime';
import { liveNavigation } from './tapRouting';

type ListNotice = { machine: string; info: BannerInfo };
type Declaration = { machines: readonly string[]; notice?: BannerInfo; failure?: ListNotice; header?: true; island?: true };
export type DeclaredNotices = { machines: readonly string[]; notices: readonly BannerInfo[]; failures: readonly ListNotice[]; header: boolean; island: boolean };
const declarations = createScreenDeclarations<Declaration>();
export const DEVICE = Platform.OS === 'android' ? 'phone' : 'iPhone';
export const RESYNCING: BannerInfo = { tone: 'info', title: 'Resyncing conversation', busy: true };

export function useMachineBanner(machines: readonly string[], options: { header?: true; island?: true } = {}) {
  useScreenDeclaration(declarations, useContext(NavigationContext), machines.length ? { machines, ...options } : undefined);
}

export function useStatusBanner(notice: BannerInfo | undefined) {
  const shown = useCalmNotice(notice);
  useScreenDeclaration(declarations, useContext(NavigationContext), shown ? { machines: [], notice: shown } : undefined);
}

export function useListFailureNotice(failure: ListNotice | undefined) {
  useScreenDeclaration(declarations, useContext(NavigationContext), failure ? { machines: [], failure } : undefined);
}

export function useDeclaredNotices(): DeclaredNotices | undefined {
  const screen = useSyncExternalStore(declarations.subscribe, declarations.current);
  return useMemo(() => {
    if (!screen.length) return undefined;
    return {
      machines: [...new Set(screen.flatMap(declaration => declaration.machines))],
      notices: screen.flatMap(declaration => declaration.notice ? [declaration.notice] : []),
      failures: screen.flatMap(declaration => declaration.failure ? [declaration.failure] : []),
      header: screen.some(declaration => declaration.header),
      island: screen.some(declaration => declaration.island),
    };
  }, [screen]);
}

export function useConnectionNotices(declared: DeclaredNotices) {
  const states = useMachineStates(declared.machines), now = useNow();
  const banners = useMachineBanners(states, now, { device: DEVICE });
  const connections = banners.filter(banner => banner.info.busy);
  const warnings = declared.island ? [] : banners.filter(banner => !banner.info.busy);
  const { settling } = floatingBanners(connections, declared.notices);
  const failure = warnings[0] ? undefined : declared.failures[0];
  return { states, connections, ...(warnings[0] ? { warning: warnings[0] } : {}), ...(failure ? { failure: { kind: 'machine' as const, ...failure } } : {}), ...(settling ? { settling } : {}), connected: states.every(entry => entry.state.kind === 'connected') };
}

export function useMachineWarning(environmentId: string, name: string, savedAt?: number): BannerInfo | undefined {
  const { machines } = useRuntime(), connection = useConnectionState(environmentId), now = useNow();
  const open = useSyncExternalStore(fn => machines.subscribeStatus(environmentId, () => fn()), () => machines.status(environmentId).kind === 'open');
  const info = open ? undefined : bannerInfo(name, connection, now, { device: DEVICE, ...(savedAt === undefined ? {} : { savedAt }) });
  return info?.busy ? undefined : info;
}

export function useBannerAction() {
  const { reconnect, source } = useRuntime();
  return (action: BannerAction, environmentId: string) => {
    if (action === 'retry') reconnect(environmentId);
    else if (action === 'reload') source.client.indexes.retry(environmentId);
    else if (!liveNavigation.isReady()) return;
    else if (action === 'pair' || action === 'connect') liveNavigation.navigate('Machine', { environmentId });
    else liveNavigation.navigate('Machines');
  };
}
