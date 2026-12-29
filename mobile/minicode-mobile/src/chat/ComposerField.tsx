import { useCallback, useEffect, useRef, useState } from 'react';
import { Pressable, StyleSheet, Text, View, useWindowDimensions, type LayoutChangeEvent, type NativeSyntheticEvent, type TextInputSelectionChangeEventData } from 'react-native';
import Animated, { Easing, useAnimatedProps, useAnimatedStyle, useSharedValue, withSequence, withTiming } from 'react-native-reanimated';
import Svg, { Path } from 'react-native-svg';
import { UNDO_SEND_DELAY_MS } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import { useGrowingHeight } from '@minicode/ui-native';
import { useMotion } from '../motion/MotionProvider';
import { useClientCommands } from '../app/ClientContext';
import { font, motion, radius } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { Icon, type IconName } from '../ui/Icon';
import { KeyboardInput } from '../ui/KeyboardInput';
import { operatorSky, operatorTint } from './operatorTint';
import { renderComposerAction } from '../ui/ComposerAction';
import { useSlashParts } from './CommandKinds';


/** The composer field grows from one line up to six, then scrolls. */
const COMPOSER_LINES = 6;
const LINE = 22;
const PADDING = 4;
/** The + and Send buttons' square; Send draws 34 pt inside it. */
const BUTTON = 38;
/** Calm, the input sits between + and Send with a 2 pt gap on each side. */
const CALM_INSET = BUTTON + 2;
/**
 * Typing, the input spans the field and its text starts where the + glyph below it does: the
 * button's 9 pt icon inset ((38 − 20) / 2) plus the glyph's 4.2 pt margin (Add01's stroke starts
 * 5 of 24 units in), less the input's 2 pt padding.
 */
const TYPING_INSET = 11;
/** Operator's glyph; its box starts at the typed text's inset, so the glyph lines up under the text. */
const OPERATOR_ICON = 18;
/**
 * How far + moves right for Operator's glyph: the glyph's box ends 29 pt in (TYPING_INSET +
 * OPERATOR_ICON) and +'s glyph then starts about 37 pt in (24 + its 13 pt inset), an 8 pt gap.
 */
const OPERATOR_ROOM = 24;

type SelectionEvent = NativeSyntheticEvent<TextInputSelectionChangeEventData>;
const ease = Easing.bezier(motion.ease[0], motion.ease[1], motion.ease[2], motion.ease[3]);
const timing = { duration: motion.fade, easing: ease };
const AnimatedPressable = Animated.createAnimatedComponent(Pressable);
/** Operator's glow as it turns on lasts a second (owner, 2026-10-14: "the input glowing for a second"). */
const GLOW_MS = 1000;
/** It brightens over the app's fade and settles over the rest of the second. */
const GLOW_RISE = { duration: motion.fade, easing: ease };
const GLOW_SETTLE = { duration: GLOW_MS - motion.fade, easing: ease };
/** At its brightest the halo is the mockup's one colored glow, the FAB's (`.fab`, app.css:168): an 18 pt blur of its color at 35 %. */
const HALO_BLUR = 18;
const HALO_ALPHA = 0.35;
const SEND_HIT_SLOP = { top: 8, right: 10, bottom: 10, left: 8 };
const SEND_HIT_SLOP_BESIDE_STOP = { top: 8, right: 10, bottom: 10, left: 2 };

/**
 * Inserts a word into draft `key` at the field's cursor, with a space before it when it would
 * otherwise join the word there and one after it unless whitespace follows, as the desktop
 * composer places a tag; the field reports its cursor through `onSelectionChange`.
 */
export function useDraftInsert(key: string): { onSelectionChange: (event: SelectionEvent) => void; insert: (text: string) => void } {
  const client = useClientCommands();
  const selection = useRef<{ start: number; end: number } | undefined>(undefined);
  const onSelectionChange = useCallback((event: SelectionEvent) => { selection.current = event.nativeEvent.selection; client.setSelection(key, selection.current); }, [client, key]);
  const insert = useCallback((inserted: string) => {
    const current = client.getSnapshot().drafts.get(key)?.text ?? '';
    const start = Math.min(selection.current?.start ?? current.length, current.length), end = Math.min(selection.current?.end ?? current.length, current.length);
    const after = current.slice(end);
    const spaced = `${start > 0 && !/\s/.test(current[start - 1]!) ? ' ' : ''}${inserted}${/^\s/.test(after) ? '' : ' '}`;
    client.edit(key, current.slice(0, start) + spaced + after);
    selection.current = { start: start + spaced.length, end: start + spaced.length };
  }, [client, key]);
  return { onSelectionChange, insert };
}

export function ComposerField({ text, attached, placeholder, editable, mode, actionKey, sendDisabled, attachDisabled, operator = false, operatorToggled = false, onChangeText, onSelectionChange, onAttach, onSend, onStop, stopDisabled = false, onFocusChange, deadlineAt, selection, edit, answer, autoFocus = false }: {
  onFocusChange?: (focused: boolean) => void; text: string; attached: boolean; placeholder: string; editable: boolean; mode: 'send' | 'stop' | 'idle' | 'undo'; actionKey?: string; sendDisabled: boolean; attachDisabled: boolean;
  deadlineAt?: number; selection?: { start: number; end: number };
  /** A queued message open in the field: the field takes the edit's tint and Send becomes this action, or Undo while the message it went as is held. */
  edit?: { label: string; icon: IconName; danger?: boolean };
  answer?: { label: string };
  autoFocus?: boolean;
  onStop?: () => void; stopDisabled?: boolean;
  operator?: boolean; operatorToggled?: boolean;
  onChangeText: (text: string) => void; onSelectionChange: (event: SelectionEvent) => void; onAttach: () => void; onSend: (actionKey?: string) => void;
}) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const { fontScale } = useWindowDimensions();
  const parts = useSlashParts(text);
  const marked = parts.some(part => part.kind);
  const line = LINE * fontScale;
  const min = line + 16, max = line * COMPOSER_LINES + 16;
  const { height, pin, measure } = useGrowingHeight(min, max, timing);
  const onMeasure = useCallback((event: LayoutChangeEvent) => measure(event.nativeEvent.layout.height), [measure]);
  // The first frame takes the layout as it stands (Reanimated resolves a style's first animations
  // to their targets); later changes animate.
  const typing = text !== '' || attached;
  const extraStop = !!onStop;
  const place = useAnimatedStyle(() => ({
    marginLeft: withTiming(typing ? TYPING_INSET : CALM_INSET + (operator ? OPERATOR_ROOM : 0), timing),
    marginRight: withTiming(typing ? TYPING_INSET : CALM_INSET + (extraStop ? BUTTON : 0), timing),
    marginBottom: withTiming(typing ? BUTTON : 0, timing),
  }), [typing, operator, extraStop]);
  const slide = useAnimatedStyle(() => ({ left: withTiming(PADDING + (operator ? OPERATOR_ROOM : 0), timing) }), [operator]);
  const [shown, setShown] = useState(operator);
  const [ring, setRing] = useState<{ on: boolean; id: number }>();
  if (operator !== shown) {
    setShown(operator);
    setRing(operatorToggled ? { on: operator, id: (ring?.id ?? 0) + 1 } : undefined);
  }
  const sendHitSlop = sendDisabled ? undefined : extraStop ? SEND_HIT_SLOP_BESIDE_STOP : SEND_HIT_SLOP;
  const primaryActionKey = actionKey ?? (edit && mode !== 'undo' ? `edit:${edit.label}` : answer ? `answer:${answer.label}` : mode);
  return <View testID="composer-field" onAccessibilityEscape={mode === 'undo' ? () => onSend(primaryActionKey) : undefined} style={[styles.field, operator && styles.operator, ...(edit ? [styles.edit] : []), ...(answer ? [styles.answer] : [])]}>
    {ring && <OperatorRing key={ring.id} on={ring.on} />}
    {/* A trailing zero-width space makes a final newline count as a line, as it does in the input. */}
    <Text testID="composer-measure" accessibilityElementsHidden importantForAccessibility="no-hide-descendants" pointerEvents="none"
      style={[styles.input, styles.measure]} onLayout={onMeasure}>{text}{'\u200b'}</Text>
    {operator && <Pressable testID="composer-operator" accessibilityRole="button" accessibilityLabel="Operator is on" accessibilityState={{ disabled: attachDisabled }} disabled={attachDisabled} onPress={onAttach}
      style={({ pressed }) => [styles.operatorGlyph, pressed && styles.pressed]}>
      <Icon name="operator" size={OPERATOR_ICON} color={operatorTint(theme).glyph} />
    </Pressable>}
    <AnimatedPressable accessibilityRole="button" accessibilityLabel="Attach" accessibilityState={{ disabled: attachDisabled }} disabled={attachDisabled} onPress={onAttach}
      style={[styles.attach, slide]}>
      {({ pressed }) => <View style={pressed && styles.pressed}><Icon name="plus" size={20} color={theme.textTertiary} /></View>}
    </AnimatedPressable>
    <Animated.View testID="composer-input" style={[{ height }, pin, place]}>
      <KeyboardInput accessory={false} onFocus={() => onFocusChange?.(true)} onBlur={() => onFocusChange?.(false)} accessibilityLabel={answer?.label ?? 'Message'} autoFocus={autoFocus} multiline {...(marked ? {} : { value: text })} selection={selection} editable={editable} onChangeText={onChangeText} onSelectionChange={onSelectionChange}
        placeholder={placeholder} placeholderTextColor={theme.textTertiary} style={styles.input}>
        {marked ? <Text>{parts.map((part, index) => part.kind ? <Text key={index} style={{ color: theme[part.kind] }}>{part.text}</Text> : part.text)}</Text> : null}
      </KeyboardInput>
    </Animated.View>
    {onStop && <Pressable accessibilityRole="button" accessibilityLabel="Stop" accessibilityState={{ disabled: stopDisabled }} disabled={stopDisabled} onPress={onStop}
      style={({ pressed }) => [styles.send, styles.stopAction, pressed && styles.pressed]}>
      <View style={styles.stop} />
    </Pressable>}
    {edit && mode !== 'undo' ? renderComposerAction({
      accessibilityRole: 'button',
      accessibilityLabel: edit.label,
      accessibilityState: { disabled: sendDisabled },
      disabled: sendDisabled,
      hitSlop: sendHitSlop,
      pressedScale: 0.92,
      actionKey: primaryActionKey,
      onPress: onSend,
      style: ({ pressed }) => [styles.send, !sendDisabled && (edit.danger ? styles.sendDanger : styles.sendOn), pressed && styles.pressed],
      children: <Icon name={edit.icon} size={19} color={sendDisabled ? theme.textFaint : edit.danger ? theme.failed : theme.onAccent} strokeWidth={2} />,
    }) : mode === 'stop' ? <Pressable accessibilityRole="button" accessibilityLabel="Stop" accessibilityState={{ disabled: sendDisabled }} disabled={sendDisabled} onPress={() => onSend('stop')}
      style={({ pressed }) => [styles.send, styles.sendOn, pressed && styles.pressed]}>
      <View style={[styles.stop, styles.stopOn]} />
    </Pressable> : renderComposerAction({
      accessibilityRole: 'button',
      accessibilityLabel: answer ? 'Continue' : mode === 'undo' ? 'Undo send' : 'Send',
      accessibilityState: { disabled: sendDisabled },
      disabled: sendDisabled,
      hitSlop: sendHitSlop,
      pressedScale: 0.92,
      actionKey: primaryActionKey,
      onPress: onSend,
      style: ({ pressed }) => [styles.send, mode !== 'idle' && styles.sendOn, pressed && styles.pressed],
      children: <>
        {mode === 'undo' && deadlineAt !== undefined && <UndoBorder deadlineAt={deadlineAt} />}
        <Icon name={mode === 'undo' ? 'undo' : 'send'} size={19} color={mode === 'send' || mode === 'undo' ? theme.onAccent : theme.textFaint} strokeWidth={2} />
      </>,
    })}
  </View>;
}

const AnimatedPath = Animated.createAnimatedComponent(Path);
const ACTION_SIZE = 34;
const RING_STROKE = 1.5;
const RING_INSET = 1 + RING_STROKE / 2;
const RING_ROUND = radius.sm - RING_INSET;
const RING_EDGE = ACTION_SIZE - 2 * RING_INSET;
const ACTION_PERIMETER = 4 * (RING_EDGE - 2 * RING_ROUND) + 2 * Math.PI * RING_ROUND;
const ACTION_RING = clockwiseFromTwelve(RING_INSET, ACTION_SIZE - RING_INSET, RING_ROUND);

function clockwiseFromTwelve(near: number, far: number, round: number): string {
  const corner = (x: number, y: number) => `A ${round} ${round} 0 0 1 ${x} ${y}`;
  const twelve = (near + far) / 2;
  return [`M ${twelve} ${near}`, `H ${far - round}`, corner(far, near + round), `V ${far - round}`, corner(far - round, far),
    `H ${near + round}`, corner(near, far - round), `V ${near + round}`, corner(near + round, near), `H ${twelve}`].join(' ');
}

/** Only the action's stroke ticks, on the existing UI-thread clock; Reduce Motion keeps a still border. */
function UndoBorder({ deadlineAt }: { deadlineAt: number }) {
  const theme = useTheme();
  const { time, active } = useMotion();
  const [start] = useState(() => ({ time: time.get(), remaining: Math.max(0, deadlineAt - Date.now()) }));
  const props = useAnimatedProps(() => {
    const remaining = active ? Math.max(0, start.remaining - (time.get() - start.time)) : UNDO_SEND_DELAY_MS;
    return { strokeDashoffset: -ACTION_PERIMETER * (1 - remaining / UNDO_SEND_DELAY_MS) };
  }, [active, start]);
  return <Svg testID="undo-send-border" pointerEvents="none" width={ACTION_SIZE} height={ACTION_SIZE} style={StyleSheet.absoluteFill}>
    <AnimatedPath d={ACTION_RING} fill="none" stroke={theme.onAccent} strokeWidth={RING_STROKE}
      strokeDasharray={[ACTION_PERIMETER, ACTION_PERIMETER]} animatedProps={props} />
  </Svg>;
}

/**
 * Operator turning on or off, drawn over the field's border (D107). On, it lights in Operator's
 * full sky with a halo and settles into the field's Operator border; off, it starts at that border
 * and eases away over the normal one. Only colors and the halo's size animate, never opacity,
 * because the field sits over the composer band's blur (D51). Under Reduce Motion, Reanimated ends
 * each timing at its target at once (`ReduceMotion.System`, its default), so nothing glows.
 */
function OperatorRing({ on }: { on: boolean }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const { glyph, border } = operatorTint(theme);
  const edge = useSharedValue(on ? operatorSky(glyph, 0) : border);
  const halo = useSharedValue(0);
  useEffect(() => {
    if (!on) { edge.set(withTiming(operatorSky(glyph, 0), timing)); return; }
    edge.set(withSequence(withTiming(glyph, GLOW_RISE), withTiming(operatorSky(glyph, 0), GLOW_SETTLE)));
    halo.set(withSequence(withTiming(1, GLOW_RISE), withTiming(0, GLOW_SETTLE)));
  }, [on, edge, halo, glyph]);
  const glow = useAnimatedStyle(() => {
    const strength = halo.get();
    return {
      borderColor: edge.get(),
      boxShadow: strength > 0 ? [{ offsetX: 0, offsetY: 0, blurRadius: HALO_BLUR * strength, spreadDistance: 0, color: operatorSky(glyph, HALO_ALPHA * strength) }] : [],
    };
  });
  return <Animated.View testID={on ? 'operator-glow' : 'operator-ease'} pointerEvents="none" style={[styles.ring, glow]} />;
}
const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  field: { minHeight: 46, padding: PADDING, borderRadius: radius.md, backgroundColor: theme.fillSubtle, borderWidth: 1, borderColor: theme.strokeControl },
  input: { flex: 1, minWidth: 0, color: theme.text, fontSize: font.body, lineHeight: LINE, paddingVertical: 8, paddingHorizontal: 2 },
  measure: { position: 'absolute', left: PADDING + TYPING_INSET, right: PADDING + TYPING_INSET, top: 0, flex: 0, opacity: 0 },
  attach: { position: 'absolute', left: PADDING, bottom: PADDING, width: BUTTON, height: BUTTON, borderRadius: radius.pill, alignItems: 'center', justifyContent: 'center' },
  operator: { borderColor: operatorTint(theme).border },
  edit: { backgroundColor: theme.accentSoft, borderColor: theme.accentLine },
  answer: { borderColor: theme.needsLine },
  operatorGlyph: { position: 'absolute', left: PADDING + TYPING_INSET, bottom: PADDING, height: BUTTON, justifyContent: 'center' },
  // Over the field's own border: absolute insets start inside it.
  ring: { position: 'absolute', top: -1, right: -1, bottom: -1, left: -1, borderRadius: radius.md, borderWidth: 1 },
  send: { position: 'absolute', right: PADDING, bottom: PADDING, width: 34, height: 34, margin: 2, borderRadius: radius.sm, alignItems: 'center', justifyContent: 'center', backgroundColor: theme.accentOff },
  sendOn: { backgroundColor: theme.accent },
  sendDanger: { backgroundColor: theme.failedSoft },
  stopAction: { right: PADDING + BUTTON },
  pressed: { transform: [{ scale: 0.92 }] },
  stop: { width: 11, height: 11, borderRadius: radius.xs, backgroundColor: theme.text },
  stopOn: { backgroundColor: theme.onAccent },
});
