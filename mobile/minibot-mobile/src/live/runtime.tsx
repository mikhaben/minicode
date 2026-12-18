import { createContext, useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from 'react';
import { StyleSheet, View, type LayoutChangeEvent, type NativeScrollEvent, type NativeSyntheticEvent } from 'react-native';
import { KeyboardAwareScrollView } from 'react-native-keyboard-controller';
import { useIsFocused, useNavigation } from '@react-navigation/native';
import type { NativeStackNavigationProp } from '@react-navigation/native-stack';
import { useStoreSelector } from '@minicode/client/react';
import { connectionStatusKind, machineStatusKind, rowDaemonState, sameConnection, shownDaemonState, type ConnectionState, type MachineConnection, type MachineStatusKind, type FilePreviewFile, type LoginProvider } from '@minicode/core';
import type { HostStatus } from '@minicode/host';
import type { Lease, SessionRef, Store } from '@minicode/client';
import type { Attachment } from '@minicode/protocol';
import type { LiveRuntime } from '../app/source';
import type { ThemeMode } from '@minicode/minibot';
import { colors, setThemeMode, themed } from '../theme/tokens';
import { PageHeader, usePageInsets } from '../settings/PageHeader';
import type { LiveCard } from './Cards';

export type LiveRoutes = { Home: undefined; File: { environmentId: string; file: FilePreviewFile }; Conversation: SessionRef; SubagentRun: SessionRef & { runId: string }; Machines: undefined; Machine: { environmentId: string }; PairMachine: { environmentId?: string }; MachineMonitor: { environmentId: string }; MachineHistory: { environmentId: string }; ThisPhone: undefined; Accounts: { environmentId: string; provider?: LoginProvider } | undefined; Archives: undefined; Settings: undefined; SettingsPage: { page: string; id?: string }; Cards: { card: LiveCard }; Photo: { environmentId: string; attachment: Attachment } };
export const RuntimeContext = createContext<LiveRuntime | null>(null);
export function useRuntime() { const runtime = useContext(RuntimeContext); if (!runtime) throw new Error('Live runtime missing'); return runtime; }
/** Whether the machine's connection is open now; a reconnecting machine keeps showing live state but must not take new actions. */
export function useHostStatus(environmentId: string): HostStatus {
  const { machines } = useRuntime();
  return useSyncExternalStore(useCallback(fn => machines.subscribeStatus(environmentId, () => fn()), [machines, environmentId]), () => machines.status(environmentId));
}
export function useMachineOpen(environmentId: string) {
  const { machines } = useRuntime();
  return useSyncExternalStore(fn => machines.subscribeStatus(environmentId, () => fn()), () => machines.status(environmentId).kind === 'open');
}
function useMachineSubscribe(environmentId: string) {
  const { machines, machineList } = useRuntime();
  return useCallback((fn: () => void) => { const status = machines.subscribeStatus(environmentId, () => fn()), list = machineList.subscribe(fn); return () => { status(); list(); }; }, [machines, machineList, environmentId]);
}
export function useMachineStatus(machine: { environmentId: string; state: 'paired' | 'disconnected' }) {
  const { machines, connection } = useRuntime(), { environmentId, state } = machine, subscribe = useMachineSubscribe(environmentId);
  const kind = useSyncExternalStore(subscribe, (): MachineStatusKind | undefined => {
    if (state === 'disconnected') return 'disconnected';
    if (!connection) return machineStatusKind({ status: machines.status(environmentId) });
    const live = connection(environmentId);
    const row = live && rowDaemonState(live);
    return row && connectionStatusKind(row);
  });
  return { kind, lastSeen: useSyncExternalStore(subscribe, () => connection?.(environmentId)?.lastSeen) };
}
function connectionState(live: MachineConnection | undefined, status: HostStatus, address: string | undefined): ConnectionState {
  const dialing = status.kind === 'connecting' || status.kind === 'reconnecting';
  return shownDaemonState(live ?? { status, grace: dialing, slow: dialing, network: true }, address === undefined ? {} : { address });
}
export function useConnectionState(environmentId: string): ConnectionState {
  const { machines, connection, machineList } = useRuntime(), subscribe = useMachineSubscribe(environmentId);
  const live = useSyncExternalStore(subscribe, () => connection?.(environmentId));
  const status = useSyncExternalStore(subscribe, () => machines.status(environmentId));
  const address = useSyncExternalStore(subscribe, () => machineList.getSnapshot().machines.find(machine => machine.environmentId === environmentId)?.baseUrl);
  return useMemo(() => connectionState(live, status, address), [live, status, address]);
}
export function useShownOffline(environmentId: string): boolean {
  const { kind } = useConnectionState(environmentId);
  return kind !== 'connected' && kind !== 'connecting';
}
export function useMachineStates(environmentIds: readonly string[]): { machine: string; name: string; state: ConnectionState }[] {
  const { machines, connection, machineList } = useRuntime(), key = environmentIds.join('\n');
  const subscribe = useCallback((fn: () => void) => {
    const ends = [machineList.subscribe(fn), ...key.split('\n').map(environmentId => machines.subscribeStatus(environmentId, () => fn()))];
    return () => { for (const end of ends) end(); };
  }, [machines, machineList, key]);
  const last = useRef<readonly unknown[]>([]);
  const parts = useSyncExternalStore(subscribe, () => {
    const saved = machineList.getSnapshot().machines;
    const next = environmentIds.flatMap(environmentId => [saved.find(machine => machine.environmentId === environmentId), connection?.(environmentId), machines.status(environmentId)]);
    if (!sameConnection(next, last.current)) last.current = next;
    return last.current;
  });
  return useMemo(() => environmentIds.flatMap((machine, index) => {
    const [saved, live, status] = parts.slice(index * 3, index * 3 + 3) as [{ name: string; baseUrl: string; state: 'paired' | 'disconnected' } | undefined, MachineConnection | undefined, HostStatus];
    if (!saved) return [];
    return [{ machine, name: saved.name, state: saved.state === 'disconnected' ? { kind: 'disconnected' as const } : connectionState(live, status, saved.baseUrl) }];
  }), [environmentIds, parts]);
}
const ALWAYS = () => () => {};
/** The Appearance choice for the row under the composer; on when the source keeps no such choice. */
export function useModelPickerShown() {
  const { modelPicker } = useRuntime();
  return { shown: useSyncExternalStore(modelPicker?.subscribe ?? ALWAYS, () => modelPicker?.shown() ?? true), set: modelPicker?.set };
}
export function useLiveNavigation() { return useNavigation<NativeStackNavigationProp<LiveRoutes>>(); }
export function useLease<T>(lease: Lease<T>) {
  useEffect(() => () => lease.release(), [lease]);
  return useStoreSelector(lease, state => state);
}
function pausableStore<T>(store: Store<T>) {
  let paused = false, held = store.getSnapshot();
  const listeners = new Set<() => void>();
  return {
    subscribe(listener: () => void) {
      listeners.add(listener);
      const stop = store.subscribe(() => { if (!paused) listener(); });
      return () => { listeners.delete(listener); stop(); };
    },
    getSnapshot: () => paused ? held : held = store.getSnapshot(),
    show(shown: boolean) {
      if (paused !== shown) return;
      paused = !shown;
      if (shown) for (const listener of [...listeners]) listener();
    },
  };
}
const revealEnds = new Set<() => void>();
export function endReveals() { for (const end of [...revealEnds]) end(); }
export function useScreenShown() {
  const navigation = useLiveNavigation(), focused = useIsFocused();
  const [revealed, setRevealed] = useState(false);
  useEffect(() => {
    const hide = () => setRevealed(false);
    revealEnds.add(hide);
    const ends = [() => revealEnds.delete(hide),
      navigation.addListener('transitionStart', event => setRevealed(!event.data.closing)),
      navigation.addListener('focus', hide),
      navigation.addListener('blur', hide),
    ];
    return () => { for (const end of ends) end(); };
  }, [navigation]);
  return focused || revealed;
}
export function useShownLease<T>(lease: Lease<T>, shown: boolean) {
  useEffect(() => () => lease.release(), [lease]);
  const gate = useMemo(() => pausableStore(lease), [lease]);
  useLayoutEffect(() => { gate.show(shown); }, [gate, shown]);
  return useStoreSelector(gate, state => state);
}
/** This phone's theme choice; choosing applies it at once. */
export function useThemeMode() {
  const { theme } = useRuntime();
  const mode = useSyncExternalStore(theme?.subscribe ?? ALWAYS, () => theme?.read() ?? 'system');
  return { mode, set(next: ThemeMode) { theme?.write(next); setThemeMode(next); } };
}
export const tokens = themed(() => ({ foreground: colors.ink, background: colors.canvas, accent: colors.accent, error: colors.attn, muted: colors.ink3, surface: colors.surface, border: colors.line, fontFamily: 'Inter-Regular', fontSize: 15 }));
const PAGE_END_AHEAD = 0.5;
type PageEndListeners = Set<() => void>;
const PageEnd = createContext<PageEndListeners | null>(null);
export function usePageEnd(listener: () => void) {
  const listeners = useContext(PageEnd);
  useEffect(() => {
    if (!listeners) return;
    listeners.add(listener);
    return () => { listeners.delete(listener); };
  }, [listeners, listener]);
}
export function Page({ title, children, scroll = false, floating, face, lead, trailing }: { title: string; children: ReactNode; scroll?: boolean; floating?: ReactNode; face?: ReactNode; lead?: ReactNode; trailing?: ReactNode }) {
  const navigation = useLiveNavigation(), insets = usePageInsets(), [scrolled, setScrolled] = useState(false);
  const [ends] = useState<PageEndListeners>(() => new Set()), extent = useRef({ offset: 0, viewport: 0, content: 0 });
  const reach = () => {
    const { offset, viewport, content } = extent.current;
    if (viewport > 0 && offset + viewport >= content - viewport * PAGE_END_AHEAD) for (const listener of [...ends]) listener();
  };
  const onScroll = (event: NativeSyntheticEvent<NativeScrollEvent>) => {
    if (face) setScrolled(event.nativeEvent.contentOffset.y > 96);
    extent.current.offset = event.nativeEvent.contentOffset.y; reach();
  };
  const onLayout = (event: LayoutChangeEvent) => { extent.current.viewport = event.nativeEvent.layout.height; reach(); };
  const onContentSizeChange = (_width: number, height: number) => { extent.current.content = height; reach(); };
  const back = () => navigation.canGoBack() ? navigation.goBack() : navigation.navigate('Home');
  return <View style={styles.setPage} onAccessibilityEscape={back}>
    {scroll ? <PageEnd.Provider value={ends}><KeyboardAwareScrollView keyboardDismissMode="on-drag" keyboardShouldPersistTaps="handled" bottomOffset={24} scrollIndicatorInsets={{ top: insets.band }} onScroll={onScroll} onLayout={onLayout} onContentSizeChange={onContentSizeChange} scrollEventThrottle={16} contentContainerStyle={[styles.body, { paddingTop: insets.top, paddingBottom: insets.bottom }]}>{children}</KeyboardAwareScrollView></PageEnd.Provider> : <View style={[styles.page, { paddingTop: insets.top }]}>{children}</View>}
    <PageHeader title={title} face={face} lead={lead} scrolled={scrolled} trailing={trailing} onBack={back} />
    {floating}
  </View>;
}
const styles = themed(() => StyleSheet.create({
  page: { flex: 1, backgroundColor: colors.canvas },
  // 09's .pset: settings pages sit on the app background, a step above the thread's canvas.
  setPage: { flex: 1, backgroundColor: colors.bg },
  // Fills the screen, so a full-page StatePanel centers on it.
  body: { flexGrow: 1, paddingHorizontal: 14, gap: 22 },
}));
