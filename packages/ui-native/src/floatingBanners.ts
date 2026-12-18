import { useCallback, useEffect, useState, useSyncExternalStore } from 'react';
import { CONNECTING_SHOWN_AFTER_MS, CONNECTING_SHOWN_FOR_MS, connectionWord, machineBanners, type BannerInfo, type ConnectionState, type MachineBanner } from '@minicode/core';

export type ScreenFocus = { addListener(event: 'focus' | 'blur', listener: () => void): () => void; isFocused(): boolean };
export type ScreenDeclarations<T> = { subscribe(listener: () => void): () => void; current(): readonly T[]; declare(screen: object, value: T): () => void };

export function createScreenDeclarations<T>(): ScreenDeclarations<T> {
  const declarations = new Map<number, { screen: object; value: T }>();
  const listeners = new Set<() => void>();
  let next = 0;
  let top: readonly T[] = [];
  const publish = () => {
    const last = declarations.size ? declarations.get(Math.max(...declarations.keys())) : undefined;
    top = last ? [...declarations.values()].filter(declaration => declaration.screen === last.screen).map(declaration => declaration.value) : [];
    for (const listener of [...listeners]) listener();
  };
  return {
    subscribe(listener) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    current: () => top,
    declare(screen, value) {
      const id = next++;
      declarations.set(id, { screen, value });
      publish();
      return () => { declarations.delete(id); publish(); };
    },
  };
}

export function useScreenDeclaration<T>(declarations: ScreenDeclarations<T>, navigation: ScreenFocus | null | undefined, value: T | undefined) {
  const [own] = useState(() => ({}));
  const screen = navigation ?? own;
  const subscribe = useCallback((listener: () => void) => {
    if (!navigation) return () => {};
    const focus = navigation.addListener('focus', listener);
    const blur = navigation.addListener('blur', listener);
    return () => { focus(); blur(); };
  }, [navigation]);
  const focused = useSyncExternalStore(subscribe, () => navigation?.isFocused() ?? true);
  const key = value === undefined ? '' : JSON.stringify(value);
  useEffect(() => {
    if (!focused || !key) return;
    return declarations.declare(screen, JSON.parse(key) as T);
  }, [declarations, focused, key, screen]);
}

export type FloatingBanner = MachineBanner | { kind: 'notice'; info: BannerInfo };
export const floatingBannerKey = (banner: FloatingBanner) => banner.kind === 'machine' ? banner.machine : banner.kind === 'notice' ? `notice:${banner.info.title}` : banner.kind;
const isPill = (banner: FloatingBanner) => banner.kind !== 'device' && banner.info.tone === 'info' && banner.info.busy === true && banner.info.action === undefined;

export function floatingBanners(connections: readonly MachineBanner[], notices: readonly BannerInfo[]): { shown: FloatingBanner[]; pill?: FloatingBanner; settling?: BannerInfo } {
  const busyNotice = (info: BannerInfo) => isPill({ kind: 'notice', info });
  const banners: FloatingBanner[] = [...connections, ...notices.filter(info => !busyNotice(info)).map(info => ({ kind: 'notice' as const, info }))];
  const pill = banners.find(isPill);
  const settling = notices.find(busyNotice);
  return { shown: banners.filter(banner => !isPill(banner) || banner === pill), ...(pill ? { pill } : {}), ...(settling ? { settling } : {}) };
}

export function pillText(banner: FloatingBanner, states: readonly { machine: string; state: ConnectionState }[]): string {
  const state = banner.kind === 'machine' ? states.find(entry => entry.machine === banner.machine)?.state : undefined;
  return state ? connectionWord(state) : banner.info.title;
}

export function useMachineBanners(states: readonly { machine: string; name: string; state: ConnectionState }[], now: number, options: { device: string; savedAt?: number }): MachineBanner[] {
  const [listed, setListed] = useState<ReadonlySet<string>>(() => new Set());
  const banners = machineBanners(states, now, { ...options, listed });
  const group = banners.find(banner => banner.kind === 'group');
  const rows = group?.kind === 'group' ? group.rows.map(row => row.machine) : [];
  if (rows.length !== listed.size || rows.some(machine => !listed.has(machine))) setListed(new Set(rows));
  return banners;
}

type CalmRun = { due: boolean; firm: boolean; shownAt?: number };

export function useCalmShown(present: boolean): boolean {
  const [run, setRun] = useState<CalmRun>();
  if (present && !run) setRun({ due: false, firm: false });
  if (!present && run && (!run.due || run.firm)) setRun(undefined);
  useEffect(() => {
    if (!run || run.firm) return;
    const next = (): CalmRun => run.due ? { ...run, firm: true } : { due: true, firm: false, shownAt: Date.now() };
    const wait = run.shownAt === undefined ? CONNECTING_SHOWN_AFTER_MS : run.shownAt + CONNECTING_SHOWN_FOR_MS - Date.now();
    const timer = setTimeout(() => setRun(current => current === run ? next() : current), wait);
    return () => clearTimeout(timer);
  }, [run]);
  return run?.due ?? false;
}

export function useCalmNotice<T>(notice: T | undefined): T | undefined {
  const key = notice === undefined ? '' : JSON.stringify(notice);
  const [last, setLast] = useState(key);
  if (key && key !== last) setLast(key);
  const shown = useCalmShown(key !== '');
  return shown && last ? JSON.parse(last) as T : undefined;
}
