import { StyleSheet, Text, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import Animated from 'react-native-reanimated';
import { connectionWord, type BannerInfo, type ConnectionState, type MachineBanner } from '@minicode/core';
import type { IconName } from '../ui/Icon';
import { useReducedMotion } from '../ui/useReducedMotion';
import { colors, shadows, themed } from '../theme/tokens';
import { type } from '../theme/type';
import { IslandMark, MachineIsland, islandEnter } from './MachineIsland';
import { useBannerAction, useConnectionNotices, useDeclaredNotices, type DeclaredNotices } from './connectionNotices';
import { useMachineDisks } from './machineDisks';

type Tone = 'dial' | 'sync';
type Casual = { key: string; tone: Tone; word: string; label: string };
type States = readonly { machine: string; state: ConnectionState }[];

export function ConnectionCorner() {
  const declared = useDeclaredNotices();
  return declared ? <Corner declared={declared} /> : null;
}

function casualOf(connections: readonly MachineBanner[], settling: BannerInfo | undefined, states: States): Casual | undefined {
  const [first] = connections;
  if (first?.kind === 'machine') {
    const state = states.find(entry => entry.machine === first.machine)?.state;
    return { key: first.machine, tone: 'dial', word: state ? connectionWord(state) : first.info.title, label: first.info.title };
  }
  if (first?.kind === 'group') {
    const words = new Set(first.rows.map(row => row.word));
    return { key: 'group', tone: 'dial', word: words.size === 1 ? [...words][0]! : first.info.title, label: first.info.title };
  }
  if (settling) return { key: `notice:${settling.title}`, tone: 'sync', word: 'Resyncing…', label: settling.title };
  return undefined;
}

function Corner({ declared }: { declared: DeclaredNotices }) {
  const inset = useSafeAreaInsets(), reduced = useReducedMotion();
  const { states, connections, warning, failure, settling, connected } = useConnectionNotices(declared);
  const casual = casualOf(connections, connected ? settling : undefined, states);
  const island = warning ?? failure;
  const disks = useMachineDisks(states.filter(entry => entry.state.kind === 'connected'));
  const disk = island ? undefined : disks.notice;
  const shown: Casual | undefined = island || disk ? undefined : casual;
  const top = declared.header ? Math.max(54, inset.top) + 58 : Math.max(50, inset.top) + 56;
  if (!shown && !island && !disk) return null;
  return <>
    {island && <WarningIsland banner={island} icon={island === failure ? 'triangle-alert' : 'wifi-off'} top={top} />}
    {disk && <MachineIsland top={top} connecting={false} icon="triangle-alert" title={disk.title} detail={disk.detail} {...disk.dismissKey ? { action: { label: 'Dismiss', dismiss: true, onPress: () => disks.dismiss(disk.dismissKey!) } } : {}} />}
    {shown && <View testID="connection-corner" pointerEvents="none" style={[styles.corner, { top, left: declared.header ? 10 : 14 }]}>
      <Animated.View key={shown.key} entering={reduced ? undefined : CHIP_IN} style={styles.origin}>
        <Chip casual={shown} />
      </Animated.View>
    </View>}
  </>;
}

function WarningIsland({ banner, icon, top }: { banner: MachineBanner; icon: IconName; top: number }) {
  const run = useBannerAction();
  const { info } = banner;
  const action = banner.kind === 'machine' && info.action ? { label: info.action.label, pair: info.action.kind !== 'retry' && info.action.kind !== 'reload', onPress: () => run(info.action!.kind, banner.machine) }
    : banner.kind === 'group' && banner.retryAll ? { label: 'Retry all', onPress: () => { for (const each of banner.retryAll!) run('retry', each); } } : undefined;
  return <MachineIsland top={top} connecting={false} icon={icon} title={info.title} {...info.detail ? { detail: info.detail } : {}} {...action ? { action } : {}} />;
}

function Chip({ casual }: { casual: Casual }) {
  const ink = casual.tone === 'dial' ? colors.attnInk : colors.accentInk;
  return <View testID="connection-chip" accessible accessibilityRole="progressbar" accessibilityLabel={casual.label} accessibilityLiveRegion="polite" style={[styles.chip, shadows.float, { backgroundColor: casual.tone === 'dial' ? colors.tone2 : colors.accent }]}>
    <IslandMark busy icon="check" ink={ink} size={26} stroke={2.6} />
    <Text numberOfLines={1} style={[styles.chipText, { color: ink }]}>{casual.word}</Text>
  </View>;
}

const CHIP_IN = islandEnter(6);
const styles = themed(() => StyleSheet.create({
  corner: { position: 'absolute', alignItems: 'flex-start' },
  origin: { transformOrigin: 'left top' },
  chip: { height: 32, flexDirection: 'row', alignItems: 'center', gap: 7, paddingVertical: 3, paddingLeft: 3, paddingRight: 13, borderRadius: 16 },
  chipText: { ...type.label, fontSize: 13, lineHeight: 16, letterSpacing: -0.13 },
}));
