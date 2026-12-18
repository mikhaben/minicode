import { Pressable, StyleSheet, Text, View } from 'react-native';
import Animated, { Easing, Keyframe } from 'react-native-reanimated';
import { Icon, type IconName } from '../ui/Icon';
import { Spinner } from '../ui/Spinner';
import { useReducedMotion } from '../ui/useReducedMotion';
import { colors, themed } from '../theme/tokens';
import { type } from '../theme/type';

/** The owner-approved island (stats-and-notices 07-island): it drops in with Night's spring over 520 ms. */
export function islandEnter(drop: number) {
  return new Keyframe({
    0: { opacity: 0, transform: [{ translateY: -drop }, { scale: 0.86 }] },
    100: { opacity: 1, transform: [{ translateY: 0 }, { scale: 1 }], easing: Easing.bezier(0.34, 1.4, 0.64, 1) },
  }).duration(520);
}
const ENTER = islandEnter(10);
export function IslandMark({ busy, icon, ink, size, stroke }: { busy: boolean; icon: IconName; ink: string; size: number; stroke?: number }) {
  return <View testID="island-mark" style={[styles.icon, { width: size, height: size, borderRadius: size / 2 }]}>{busy ? <Spinner size={size / 2} color={ink} /> : <Icon name={icon} size={size / 2} color={ink} {...stroke === undefined ? {} : { strokeWidth: stroke }} />}</View>;
}
/**
 * The colored capsule under the header row while a conversation's machine can't serve it: amber while connecting, coral
 * otherwise with what clears it (Retry, or Pair again on Machines), dark ink on the fill as the desktop draws it.
 */
export function MachineIsland({ connecting, icon = 'wifi-off', title, detail, top, action }: { connecting: boolean; icon?: IconName; title: string; detail?: string; top: number; action?: { label: string; pair?: boolean; dismiss?: boolean; onPress(): void } }) {
  const reduced = useReducedMotion();
  return <View pointerEvents="box-none" style={[styles.position, { top }]}>
    <Animated.View entering={reduced ? undefined : ENTER} accessibilityRole={connecting ? 'progressbar' : 'alert'} accessibilityLabel={connecting ? title : undefined} style={[styles.island, { backgroundColor: connecting ? colors.tone2 : colors.attn }, !action && styles.textEnd]}>
      <IslandMark busy={connecting} icon={icon} ink={colors.attnInk} size={44} />
      <View style={styles.text}><Text numberOfLines={2} style={styles.title}>{title}</Text>{detail && <Text numberOfLines={2} style={styles.detail}>{detail}</Text>}</View>
      {action && <Pressable accessibilityRole="button" onPress={action.onPress} style={({ pressed }) => [styles.button, pressed && styles.pressed]}><Icon name={action.dismiss ? 'x' : action.pair ? 'link' : 'rotate-cw'} size={16} color={colors.ink} /><Text style={styles.buttonText}>{action.label}</Text></Pressable>}
    </Animated.View>
  </View>;
}
/** The island's 56 pt height and the 8 pt gap under it, which the thread clears at its top. */
export const ISLAND_ROOM = 64;
const styles = themed(() => StyleSheet.create({
  position: { position: 'absolute', left: 10, right: 10, alignItems: 'center' },
  island: { flexDirection: 'row', alignItems: 'center', gap: 12, maxWidth: '100%', minHeight: 56, padding: 6, borderRadius: 28, shadowColor: '#000', shadowOpacity: 0.9, shadowRadius: 20, shadowOffset: { width: 0, height: 18 } },
  textEnd: { paddingRight: 24 },
  icon: { alignItems: 'center', justifyContent: 'center', backgroundColor: 'rgba(0,0,0,.13)' },
  text: { flexShrink: 1, gap: 2 },
  title: { ...type.label, fontSize: 15.5, lineHeight: 20, letterSpacing: -0.155, color: colors.attnInk },
  detail: { ...type.meta, color: colors.attnInk, opacity: 0.72 },
  button: { height: 44, flexDirection: 'row', alignItems: 'center', gap: 8, paddingLeft: 16, paddingRight: 20, borderRadius: 999, backgroundColor: colors.attnInk },
  pressed: { transform: [{ scale: 0.97 }] },
  buttonText: { ...type.label, color: colors.ink },
}));
