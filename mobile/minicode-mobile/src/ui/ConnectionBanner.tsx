import { useCallback, useContext, useLayoutEffect, useMemo, useRef, useSyncExternalStore } from 'react';
import { ActivityIndicator, Pressable, StyleSheet, Text, View, type LayoutChangeEvent } from 'react-native';
import Animated, { Easing, Keyframe } from 'react-native-reanimated';
import { NavigationContext } from '@react-navigation/native';
import { storageDismissKey, storageNotice, type BannerAction, type BannerInfo, type ConnectionState, type MachineBanner } from '@minicode/core';
import { createScreenDeclarations, floatingBannerKey, floatingBanners, pillText, useCalmNotice, useMachineBanners, useScreenDeclaration, type FloatingBanner } from '@minicode/ui-native';
import { NATIVE_SHADOW, OPACITY, type ThemeTokens } from '@minicode/theme';
import { machineConnection, onMachineConnections, reconnectMachine } from '../app/hostRuntime';
import { useMinute } from '../features/automations/AutomationRow';
import { addMachine, connectMachine, savedMachines } from '../data/machineList';
import { DEVICE_WORD, machineDisk, shownMachineState, subscribeMachines, useMachineStates, type MachineKey } from '../data/machines';
import { subscribePrefs } from '../data/prefs';
import { getSessionIndex } from '../data/sessionIndex';
import { font, lineHeight, motion, radius, space } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Frosted } from './Frosted';
import { Icon } from './Icon';
import { useScreenInsets } from './PageHeader';


type ListBanner = { machine: MachineKey; info: BannerInfo };
type DiskBanner = { machine: MachineKey; info: BannerInfo; dismissKey?: string };
type Declared = { machines: readonly MachineKey[]; savedAt?: number; notices: readonly BannerInfo[]; failures: readonly ListBanner[]; disks: readonly DiskBanner[] };
type Declaration = { machines: readonly MachineKey[]; savedAt?: number; notice?: BannerInfo; failure?: ListBanner };
const declarations = createScreenDeclarations<Declaration>();
function declaredOf(screen: readonly Declaration[]): Omit<Declared, 'disks'> | undefined {
  if (!screen.length) return undefined;
  const savedAt = screen.find(declaration => declaration.savedAt !== undefined)?.savedAt;
  return {
    machines: [...new Set(screen.flatMap(declaration => declaration.machines))],
    ...(savedAt === undefined ? {} : { savedAt }),
    notices: screen.flatMap(declaration => declaration.notice ? [declaration.notice] : []),
    failures: screen.flatMap(declaration => declaration.failure ? [declaration.failure] : []),
  };
}

function useDeclaration(declaration: Declaration | undefined) {
  useScreenDeclaration(declarations, useContext(NavigationContext), declaration);
}

export function useConnectionBanner(machines: readonly MachineKey[], savedAt?: number) {
  useDeclaration(machines.length ? { machines, ...(savedAt === undefined ? {} : { savedAt }) } : undefined);
}

export function useStatusBanner(notice: BannerInfo | undefined) {
  const shown = useCalmNotice(notice);
  useDeclaration(shown ? { machines: [], notice: shown } : undefined);
}

export function useListFailureBanner(failure: ListBanner | undefined) {
  useDeclaration(failure ? { machines: [], failure } : undefined);
}

const dismissedDisks = new Set<string>();
const diskListeners = new Set<() => void>();
function dismissDisk(key: string) {
  dismissedDisks.add(key);
  for (const listener of [...diskListeners]) listener();
}
function subscribeUnconnected(listener: () => void) {
  diskListeners.add(listener);
  const ends = [declarations.subscribe(listener), onMachineConnections(listener), subscribePrefs(listener), subscribeMachines(listener), () => { diskListeners.delete(listener); }];
  return () => { for (const end of ends) end(); };
}
function diskBanners(machines: readonly MachineKey[]): DiskBanner[] {
  const saved = savedMachines();
  return machines.flatMap(machine => {
    const entry = saved.find(item => item.environmentId === machine);
    const disk = machineDisk(machine);
    const connected = entry && shownMachineState(entry, machineConnection(machine)).kind === 'connected';
    const notice = connected && disk && storageNotice(entry.name, disk.storage);
    if (!disk || !notice) return [];
    const dismissKey = notice.dismissible ? storageDismissKey(machine, disk.bootId) : undefined;
    if (dismissKey && dismissedDisks.has(dismissKey)) return [];
    return [{ machine, info: { tone: 'warn', title: notice.title, detail: notice.detail }, ...(dismissKey ? { dismissKey } : {}) }];
  });
}
function unconnectedKey(): string {
  const shown = declaredOf(declarations.current());
  if (!shown) return '';
  const saved = savedMachines();
  const machines = shown.machines.filter(machine => {
    const entry = saved.find(item => item.environmentId === machine);
    return !entry || shownMachineState(entry, machineConnection(machine)).kind !== 'connected';
  });
  const disks = diskBanners(shown.machines);
  return machines.length || shown.notices.length || shown.failures.length || disks.length ? JSON.stringify({ machines, savedAt: shown.savedAt, notices: shown.notices, failures: shown.failures, disks }) : '';
}

let bannerVisible = false;
let bannerHeight = 0;
const visibilityListeners = new Set<() => void>();
const heightListeners = new Set<() => void>();
function setBannerVisible(next: boolean) {
  if (bannerVisible === next) return;
  bannerVisible = next;
  for (const listener of [...visibilityListeners]) listener();
}
function setBannerHeight(next: number) {
  if (bannerHeight === next) return;
  bannerHeight = next;
  for (const listener of [...heightListeners]) listener();
}
function subscribeBannerVisibility(listener: () => void) {
  visibilityListeners.add(listener);
  return () => { visibilityListeners.delete(listener); };
}
function subscribeBannerHeight(listener: () => void) {
  heightListeners.add(listener);
  return () => { heightListeners.delete(listener); };
}
export function useConnectionBannerVisible(): boolean {
  return useSyncExternalStore(subscribeBannerVisibility, () => bannerVisible);
}
export function useConnectionBannerHeight(): number {
  return useSyncExternalStore(subscribeBannerHeight, () => bannerHeight);
}

export function ConnectionBannerOverlay() {
  const key = useSyncExternalStore(subscribeUnconnected, unconnectedKey);
  const declared = useMemo(() => key ? JSON.parse(key) as Declared : undefined, [key]);
  useLayoutEffect(() => { if (!declared) { setBannerVisible(false); setBannerHeight(0); } }, [declared]);
  useLayoutEffect(() => () => { setBannerVisible(false); setBannerHeight(0); }, []);
  return declared ? <Banners declared={declared} /> : null;
}


function Banners({ declared }: { declared: Declared }) {
  const styles = useStyles(makeStyles);
  const { header } = useScreenInsets();
  const { banners: connections, states } = useConnectionBanners(declared.machines, declared.savedAt);
  const { shown, pill, settling: notice } = floatingBanners(connections, declared.notices);
  const visible = shown.length > 0 || !!notice || declared.failures.length > 0 || declared.disks.length > 0;
  const pillOnly = visible && declared.failures.length === 0 && declared.disks.length === 0
    && (shown.length === 0 ? !!notice : shown.length === 1 && shown[0] === pill);
  const visibleRef = useRef(visible);
  const measured = useRef(0);
  useLayoutEffect(() => {
    visibleRef.current = visible;
    setBannerVisible(visible);
    if (!visible) {
      measured.current = 0;
      setBannerHeight(0);
      return;
    }
    setBannerHeight(measured.current > 0 ? measured.current : pillOnly ? PILL : 0);
  }, [visible, pillOnly]);
  useLayoutEffect(() => () => { visibleRef.current = false; measured.current = 0; setBannerVisible(false); setBannerHeight(0); }, []);
  const onLayout = useCallback((event: LayoutChangeEvent) => {
    if (!visibleRef.current) return;
    const height = event.nativeEvent.layout.height;
    if (height > 0) {
      measured.current = height;
      setBannerHeight(height);
    }
  }, []);
  if (!visible) return null;
  return <View testID="banner-overlay" pointerEvents="box-none" onLayout={onLayout} style={[styles.overlay, { top: header + space.sm }]}>
    {shown.map(banner => banner === pill
      ? <StatusPill key={floatingBannerKey(banner)} label={banner.info.title} text={pillText(banner, states)} />
      : <Animated.View key={floatingBannerKey(banner)} entering={RISE} style={styles.floating}><BannerCard banner={banner} /></Animated.View>)}
    {declared.failures.map(failure => <Animated.View key={`list:${failure.machine}`} entering={RISE} style={styles.floating}><BannerCard banner={{ kind: 'machine', ...failure }} icon="alert" /></Animated.View>)}
    {declared.disks.map(disk => <Animated.View key={`disk:${disk.machine}`} entering={RISE} style={styles.floating}><BannerCard banner={{ kind: 'notice', info: disk.info }} icon="alert" {...(disk.dismissKey ? { onDismiss: () => dismissDisk(disk.dismissKey!) } : {})} /></Animated.View>)}
    {notice && connections.length === 0 && <StatusPill key={`notice:${notice.title}`} label={notice.title} text={notice.title} />}
  </View>;
}

function useConnectionBanners(machines: readonly MachineKey[], savedAt?: number): { banners: MachineBanner[]; states: readonly { machine: MachineKey; state: ConnectionState }[] } {
  const states = useMachineStates(machines);
  // The shared clock's minute, so "last seen" and "Last updated" age while the card shows.
  const now = useMinute();
  const banners = useMachineBanners(states, now, { device: DEVICE_WORD, ...(savedAt === undefined ? {} : { savedAt }) });
  return { banners, states };
}

function StatusPill({ label, text }: { label: string; text: string }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  return <Animated.View testID="banner-pill" entering={RISE} accessible accessibilityRole="summary" accessibilityLabel={label} pointerEvents="none" style={styles.pillFloat}>
    <Frosted tone="toast" radius={PILL / 2} style={styles.pill}>
      <View style={styles.pillGlyph}>
        <ActivityIndicator testID="banner-spinner" size="small" color={theme.textSecondary} style={styles.spinner} />
      </View>
      <Text numberOfLines={1} style={styles.pillText}>{text}</Text>
    </Frosted>
  </Animated.View>;
}

function BannerCard({ banner, icon = 'wifiOff', onDismiss }: { banner: FloatingBanner; icon?: 'wifiOff' | 'alert'; onDismiss?: () => void }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const { info } = banner;
  const warn = info.tone === 'warn';
  const label = info.detail ? `${info.title}. ${info.detail}` : info.title;
  const machine = banner.kind === 'machine' ? banner.machine : undefined;
  return <Frosted tone="toast" radius={radius.lg} {...(warn ? { edge: theme.needsLine } : {})}>
    <View testID="banner-card" accessibilityRole="summary" accessibilityLabel={label} style={[styles.card, warn && styles.warnWash]}>
      <View style={styles.head}>
        <View style={styles.glyph}>
          {info.busy ? <ActivityIndicator testID="banner-spinner" size="small" color={theme.textSecondary} style={styles.spinner} /> : <Icon name={icon} size={16} color={warn ? theme.needs : theme.textSecondary} />}
        </View>
        <Text style={styles.title}>{info.title}</Text>
      </View>
      {info.detail ? <Text style={styles.detail}>{info.detail}</Text> : null}
      {banner.kind === 'group' ? banner.rows.map(row => <View key={row.machine} testID={`banner-row-${row.machine}`} style={styles.row}>
        <View style={styles.rowHead}>
          {row.busy && <ActivityIndicator size="small" color={theme.textSecondary} style={styles.spinner} />}
          <Text style={styles.rowName}>{row.name}</Text>
        </View>
        <Text style={styles.detail}>{row.detail ? `${row.word} · ${row.detail}` : row.word}</Text>
        {row.action && <BannerButton label={row.action.label} accessibilityLabel={`${row.action.label} ${row.name}`} warn={warn} onPress={() => runBannerAction(row.action!.kind, row.machine)} />}
      </View>) : null}
      {banner.kind === 'group' && banner.retryAll && <BannerButton label="Retry all" accessibilityLabel="Retry all" warn={warn} onPress={() => { for (const each of banner.retryAll!) runBannerAction('retry', each); }} />}
      {info.action && machine !== undefined && <BannerButton label={info.action.label} accessibilityLabel={info.action.label} warn={warn} onPress={() => runBannerAction(info.action!.kind, machine)} />}
      {onDismiss && <BannerButton label="Dismiss" accessibilityLabel={`Dismiss: ${info.title}`} warn={warn} onPress={onDismiss} />}
    </View>
  </Frosted>;
}

function BannerButton({ label, accessibilityLabel, warn, onPress }: { label: string; accessibilityLabel: string; warn: boolean; onPress: () => void }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  return <Pressable accessibilityRole="button" accessibilityLabel={accessibilityLabel} hitSlop={4} onPress={onPress}
    style={({ pressed }) => [styles.action, !warn && styles.infoAction, pressed && (warn ? styles.warnPressed : styles.infoPressed)]}>
    <Text style={[styles.actionLabel, { color: warn ? theme.needs : theme.text }]}>{label}</Text>
  </Pressable>;
}

/**
 * What a banner's button does for its machine: Connect and Pair again pair it again (a reset one
 * as a new machine), Retry redials it now, which the banner then shows connecting.
 */
export function runBannerAction(action: BannerAction, machine: MachineKey) {
  if (action === 'retry') reconnectMachine(machine);
  else if (action === 'reload') getSessionIndex(machine).retry();
  else if (action === 'add') addMachine();
  else connectMachine(machine);
}

/** The mockup's 18% warn mix over a transparent ground (`color-mix(in srgb, var(--warn) 18%, transparent)`). */
function alpha(hex: string, amount: number): string {
  return `${hex.slice(0, 7)}${Math.round(amount * 255).toString(16).padStart(2, '0')}`;
}
/** The title's line, so the icon and the spinner sit centered on its first line however it wraps. */
const TITLE_LINE = 20;
const PILL = lineHeight.meta + space.md;
const GLYPH = 16;
const RISE_MS = 260;
const RISE = new Keyframe({
  0: { transform: [{ translateY: -4 }, { scale: 0.96 }] },
  100: { transform: [{ translateY: 0 }, { scale: 1 }], easing: Easing.bezier(motion.ease[0], motion.ease[1], motion.ease[2], motion.ease[3]) },
}).duration(RISE_MS);
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  overlay: { position: 'absolute', left: 0, right: 0, alignItems: 'center', gap: space.sm, paddingHorizontal: space.sm, zIndex: 20 },
  floating: { alignSelf: 'stretch', borderRadius: radius.lg, ...NATIVE_SHADOW.float },
  pillFloat: { alignSelf: 'center', maxWidth: '100%', borderRadius: PILL / 2, ...NATIVE_SHADOW.float },
  pill: { height: PILL, flexDirection: 'row', alignItems: 'center', gap: space.sm, paddingLeft: space.sm, paddingRight: space.md },
  pillGlyph: { width: GLYPH, height: GLYPH, alignItems: 'center', justifyContent: 'center' },
  pillText: { flexShrink: 1, color: theme.text, fontSize: font.meta, lineHeight: lineHeight.meta, fontWeight: '600' },
  card: { padding: space.md, gap: space.xs },
  warnWash: { backgroundColor: theme.needsSoft },
  head: { flexDirection: 'row', alignItems: 'flex-start', gap: space.sm },
  glyph: { height: TITLE_LINE, justifyContent: 'center' },
  // ActivityIndicator's small size is 20 pt; scaled to the 16 pt icon it stands in for.
  spinner: { transform: [{ scale: 0.8 }] },
  title: { flex: 1, minWidth: 0, color: theme.text, fontSize: font.cardHeader, lineHeight: TITLE_LINE, fontWeight: '600' },
  detail: { color: theme.textSecondary, fontSize: font.meta, lineHeight: lineHeight.meta },
  row: { gap: 2, marginTop: space.xs, paddingTop: space.sm, borderTopWidth: StyleSheet.hairlineWidth, borderTopColor: theme.strokeControl },
  rowHead: { flexDirection: 'row', alignItems: 'center', gap: space.xs },
  rowName: { flex: 1, minWidth: 0, color: theme.text, fontSize: font.bodySmall, fontWeight: '600' },
  action: { alignSelf: 'flex-end', paddingVertical: 6, paddingHorizontal: 10, borderRadius: radius.sm },
  infoAction: { backgroundColor: theme.fillControl },
  warnPressed: { backgroundColor: alpha(theme.needs, 0.18) },
  infoPressed: { opacity: OPACITY.pressed },
  actionLabel: { fontSize: font.settingsValue, fontWeight: '600' },
});
