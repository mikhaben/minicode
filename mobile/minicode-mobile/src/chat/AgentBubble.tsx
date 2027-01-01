import { memo, useCallback, useEffect, useMemo, useState, type ReactNode } from 'react';
import { StyleSheet, Text, useWindowDimensions, View, type AccessibilityActionEvent, type LayoutChangeEvent, type LayoutRectangle, type StyleProp, type ViewStyle } from 'react-native';
import { Gesture, GestureDetector } from 'react-native-gesture-handler';
import { useReanimatedKeyboardAnimation } from 'react-native-keyboard-controller';
import Animated, { Easing, LayoutAnimationConfig, useAnimatedProps, useAnimatedReaction, useAnimatedStyle, useSharedValue, withSpring, withTiming, type SharedValue } from 'react-native-reanimated';
import Svg, { Path } from 'react-native-svg';
import { scheduleOnRN } from 'react-native-worklets';
import { pinnedPillLabel, pinnedSummary, type PinnedSummary } from '@minicode/core';
import { NATIVE_SHADOW, type ThemeTokens } from '@minicode/theme';
import { retained } from '../app/types';
import { useListedChildSessions } from '../data/agents';
import { useSessionJobCounts } from '../data/jobs';
import type { MachineKey } from '../data/machines';
import { prefsSnapshot, updatePrefs, usePrefs, type BubbleAnchor } from '../data/prefs';
import { useSessionSelector } from '../data/sessionStore';
import { usePinsFeed } from '../features/pins/feed';
import { useSessionTaskList } from '../features/pins/taskList';
import { useMotion, useMotionPlays } from '../motion/MotionProvider';
import { font, motion, radius, sheetSpring, size, space } from '../theme/type';
import { useStyles, useTheme } from '../theme/ThemeProvider';
import { useConnectionBannerHeight } from '../ui/ConnectionBanner';
import { Frosted } from '../ui/Frosted';
import { Icon, type IconName } from '../ui/Icon';
import { useScreenInsets } from '../ui/PageHeader';
import { agentsPill, anchorPoint, blockTransform, BUBBLE_GAP, BUBBLE_HEIGHT, bubbleFrame, bubbleRowOverDock, crewOf, nearestAnchor, ORBIT_MS, orbitLight, orbitSegments, type BubbleFrame } from './agentBubbleModel';
import { retainedRunsReader } from './builtinRuns';
import { MIN_PROMPTS, promptCount } from './prompts';


const HEIGHT = BUBBLE_HEIGHT;
/** The chat header tile's mascot size (`ChatHeader` TILE × 0.46), for the pill's and the objectives bubble's glyphs. */
const GLYPH = 18;
const PAD = (HEIGHT - GLYPH) / 2;
/** The frosted edge the orbit light runs along. */
const EDGE = 1;
const WAITING_RING_WIDTH = 1.5;
const DIGIT_WIDTH = 0.65;
/** Straight pieces of the orbit's outline: about 3 pt each round a two-digit pill. */
const ORBIT_SEGMENTS = 56;
const ease = Easing.bezier(motion.ease[0], motion.ease[1], motion.ease[2], motion.ease[3]);
/** A bubble grows in from nothing and shrinks away, by scale alone: it is frosted, so its opacity never animates (D51). */
const POP = { duration: motion.bubble, easing: ease };

function grow() {
  'worklet';
  return { initialValues: { transform: [{ scale: 0 }] }, animations: { transform: [{ scale: withTiming(1, POP) }] } };
}
function shrink() {
  'worklet';
  return { initialValues: { transform: [{ scale: 1 }] }, animations: { transform: [{ scale: withTiming(0, POP) }] } };
}

/** Saves where a drag left the bubbles, for every chat on this iPhone. */
function keep(anchor: BubbleAnchor) {
  if (prefsSnapshot().prefs.agentBubble !== anchor) updatePrefs({ agentBubble: anchor });
}
const rightSide = (anchor: BubbleAnchor) => {
  'worklet';
  return anchor === 'top-right' || anchor === 'bottom-right';
};

export function AgentBubble({ machineKey, sessionId, composerHeight, keyboardOffset, bubbleRow, onAgents, onJobs, onObjectives, onPrompts, onPinned }: {
  machineKey: MachineKey; sessionId: string; composerHeight: SharedValue<number>; bubbleRow: SharedValue<LayoutRectangle | null>;
  /** How much farther the composer dock rises than the keyboard (`KeyboardStickyView`'s opened offset). */
  keyboardOffset: number;
  onAgents: () => void;
  onJobs: () => void;
  onObjectives: () => void;
  onPrompts: () => void;
  onPinned: () => void;
}) {
  const children = useListedChildSessions(machineKey, sessionId);
  const [runsOf] = useState(retainedRunsReader);
  const runs = useSessionSelector(machineKey, sessionId, runsOf);
  const pill = useMemo(() => agentsPill(crewOf(children, runs)), [children, runs]);
  const jobs = useSessionJobCounts(machineKey, sessionId);
  const objectives = useSessionSelector(machineKey, sessionId, state => {
    const value = retained(state);
    return value?.session.inboxAsk ? 0 : value?.objectives?.length ?? 0;
  });
  const prompts = useSessionSelector(machineKey, sessionId, state => {
    const value = retained(state);
    return promptCount(value?.session.blocks ?? []);
  });
  const taskList = useSessionTaskList(machineKey, sessionId);
  const pins = usePinsFeed(machineKey, sessionId, state => state.notes);
  const pinned = useMemo(() => pinnedSummary(taskList, pins), [taskList, pins]);
  return <Floating tone={pill?.tone} active={pill?.active ?? 0} total={pill?.total ?? 0} activeJobs={jobs.active} totalJobs={jobs.total} objectives={objectives} prompts={prompts} pinned={pinned} composerHeight={composerHeight} keyboardOffset={keyboardOffset} bubbleRow={bubbleRow}
    onAgents={onAgents} onJobs={onJobs} onObjectives={onObjectives} onPrompts={onPrompts} onPinned={onPinned} />;
}

type FloatingProps = {
  tone: 'working' | 'needs' | 'quiet' | undefined; active: number; total: number; activeJobs: number; totalJobs: number; objectives: number; prompts: number; pinned: PinnedSummary | undefined; composerHeight: SharedValue<number>; keyboardOffset: number;
  bubbleRow: SharedValue<LayoutRectangle | null>;
  onAgents: () => void; onJobs: () => void; onObjectives: () => void; onPrompts: () => void; onPinned: () => void;
};
const Floating = memo(function Floating({ tone, active, total, activeJobs, totalJobs, objectives, prompts, pinned, composerHeight, keyboardOffset, bubbleRow, onAgents, onJobs, onObjectives, onPrompts, onPinned }: FloatingProps) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const { width, height, fontScale } = useWindowDimensions();
  const { header } = useScreenInsets();
  const saved = usePrefs().prefs.agentBubble;
  const plays = useMotionPlays();
  const keyboard = useReanimatedKeyboardAnimation();
  const hasAgents = tone !== undefined, hasJobs = totalJobs > 0, hasObjectives = objectives > 0, hasPrompts = prompts >= MIN_PROMPTS;
  const drawn = hasAgents || hasJobs || hasObjectives || hasPrompts || pinned !== undefined;
  const pinnedWorking = (pinned?.tasks?.in_progress ?? 0) > 0;
  const pinnedWaiting = (pinned?.waiting ?? 0) > 0;
  const otherPills = Number(hasAgents) + Number(hasJobs) + Number(hasObjectives) + Number(hasPrompts);
  const activeWidth = (count: number) => count > 0 ? space.xs + String(count).length * font.meta * DIGIT_WIDTH * fontScale : 0;
  const pinnedMaxWidth = width - 2 * space.md - otherPills * (HEIGHT + BUBBLE_GAP) - activeWidth(active) - activeWidth(activeJobs);
  const bannerHeight = useConnectionBannerHeight();
  const bannerClearance = bannerHeight > 0 ? bannerHeight + space.sm : 0;
  const ink = tone === 'working' ? theme.working : tone === 'needs' ? theme.needs : theme.textSecondary;

  const anchor = useSharedValue<BubbleAnchor>(saved);
  useEffect(() => { anchor.set(saved); }, [anchor, saved]);
  // The bubbles' distance from their anchor: the drag, then the snap's spring back to zero.
  const dx = useSharedValue(0), dy = useSharedValue(0);
  const start = useSharedValue({ x: 0, y: 0 });
  const blockWidth = useSharedValue<number>(HEIGHT);

  const frame = useCallback((): BubbleFrame => {
    'worklet';
    return bubbleFrame({
      width, height, header, bannerClearance, keyboardHeight: keyboard.height.value, keyboardProgress: keyboard.progress.value, keyboardOffset,
      composerHeight: composerHeight.value,
    }, blockWidth.value);
  }, [width, height, header, bannerClearance, keyboard, keyboardOffset, composerHeight, blockWidth]);
  // Each bubble needs its own pan: a gesture attaches to one view. Both move the same block.
  const drags = useMemo(() => {
    const drag = (testId: string) => Gesture.Pan().withTestId(testId)
      .onStart(() => { start.set({ x: dx.get(), y: dy.get() }); })
      .onUpdate(event => { dx.set(start.get().x + event.translationX); dy.set(start.get().y + event.translationY); })
      .onEnd(() => {
        const at = frame(), from = anchorPoint(anchor.get(), at);
        const x = from.x + dx.get(), y = from.y + dy.get();
        const next = nearestAnchor(x, y, at), to = anchorPoint(next, at);
        anchor.set(next);
        dx.set(x - to.x); dy.set(y - to.y);
        dx.set(plays ? withSpring(0, sheetSpring) : 0);
        dy.set(plays ? withSpring(0, sheetSpring) : 0);
        scheduleOnRN(keep, next);
      });
    return { agents: drag('agent-bubble drag'), jobs: drag('job-bubble drag'), objectives: drag('objective-bubble drag'), prompts: drag('prompt-bubble drag'), pinned: drag('pinned-bubble drag') };
  }, [start, dx, dy, anchor, frame, plays]);
  // Reads the lines itself: a mapper subscribes to the shared values in its own closure, not in a worklet it calls.
  const place = useAnimatedStyle(() => ({
    transform: blockTransform(anchor.get(), bubbleFrame({
      width, height, header, bannerClearance, keyboardHeight: keyboard.height.get(), keyboardProgress: keyboard.progress.get(), keyboardOffset,
      composerHeight: composerHeight.get(),
    }, blockWidth.get()), dx.get(), dy.get()),
  }));
  useAnimatedReaction(() => drawn ? bubbleRowOverDock(anchor.get(), {
    width, height, header, bannerClearance, keyboardHeight: keyboard.height.get(), keyboardProgress: keyboard.progress.get(), keyboardOffset,
    composerHeight: composerHeight.get(),
  }, blockWidth.get()) : null, row => { bubbleRow.set(row); });
  const agentsLabel = tone === 'working' ? `Agents, ${active} working of ${total}` : tone === 'needs' ? `Agents, ${active} waiting for you of ${total}` : `Agents, ${total}`;
  const jobsLabel = activeJobs ? `Jobs, ${activeJobs} active of ${totalJobs}` : `Jobs, ${totalJobs}`;
  const jobsInk = activeJobs ? theme.working : theme.textSecondary;
  return <LayoutAnimationConfig skipEntering skipExiting><View pointerEvents="box-none" style={styles.layer}>
    <Animated.View testID="agent-bubbles" pointerEvents="box-none" style={[styles.block, rightSide(saved) && styles.fromRight, place]} onLayout={event => { blockWidth.set(event.nativeEvent.layout.width); }}>
      {hasAgents && <Bubble id="agent-bubble" label={agentsLabel} drag={drags.agents} plays={plays} onOpen={onAgents}
        over={<>
          {tone === 'working' && <Orbit id="agent-pill" color={theme.working} />}
          {bubbleCount(styles, theme, 'agent-bubble-count', total)}
        </>}>
        <Icon name="bot" size={GLYPH} color={ink} />
        {active > 0 && <Text testID="agent-bubble-active" style={[styles.segmentText, { color: ink }]}>{active}</Text>}
      </Bubble>}
      {hasJobs && <Bubble id="job-bubble" label={jobsLabel} drag={drags.jobs} plays={plays} onOpen={onJobs}
        over={<>
          {activeJobs > 0 && <Orbit id="job-pill" color={theme.working} />}
          {bubbleCount(styles, theme, 'job-bubble-count', totalJobs)}
        </>}>
        <Icon name="listEnd" size={GLYPH} color={jobsInk} />
        {activeJobs > 0 && <Text testID="job-bubble-active" style={[styles.segmentText, { color: jobsInk }]}>{activeJobs}</Text>}
      </Bubble>}
      {hasObjectives && <Bubble id="objective-bubble" label={`Objectives, ${objectives}`} drag={drags.objectives} plays={plays} onOpen={onObjectives}
        over={objectives > 1 && bubbleCount(styles, theme, 'objective-bubble-count', objectives)}>
        <Icon name="target" size={GLYPH} color={theme.textTertiary} />
      </Bubble>}
      {hasPrompts && <Bubble id="prompt-bubble" label={`Your messages, ${prompts}`} drag={drags.prompts} plays={plays} onOpen={onPrompts}
        over={bubbleCount(styles, theme, 'prompt-bubble-count', prompts)}>
        <Icon name="message" size={GLYPH} color={theme.textTertiary} />
      </Bubble>}
      {pinned && <Bubble id="pinned-bubble" label={pinnedPillLabel(pinned)} drag={drags.pinned} plays={plays} onOpen={onPinned}
        faceStyle={[styles.pinnedFace, { maxWidth: pinnedMaxWidth }]}
        over={<>
          {pinnedWaiting && <View testID="pinned-bubble-waiting" pointerEvents="none" style={[styles.ring, { borderWidth: WAITING_RING_WIDTH, borderColor: theme.needs }]} />}
          {pinnedWorking && <Orbit id="pinned-pill" color={theme.working} inset={pinnedWaiting ? WAITING_RING_WIDTH : 0} />}
          {pinnedWorking && !pinnedWaiting && !plays && <View testID="pinned-bubble-still" pointerEvents="none" style={[styles.ring, { borderColor: theme.working }]} />}
        </>}>
        <PinnedFace pinned={pinned} />
      </Bubble>}
    </Animated.View>
  </View></LayoutAnimationConfig>;
});

/**
 * One frosted bubble: a tap opens it, a drag moves both. It grows in on mount and
 * shrinks away on unmount, while its own press scale stays separate from both. `over` draws on
 * top of its face: a count badge or the orbit light.
 */
function Bubble({ id, label, drag, plays, over, onOpen, faceStyle, children }: {
  id: string; label: string; drag: ReturnType<typeof Gesture.Pan>; plays: boolean; over: ReactNode;
  onOpen: () => void; faceStyle?: StyleProp<ViewStyle>; children: ReactNode;
}) {
  const styles = useStyles(makeStyles);
  const pressed = useSharedValue(false);
  const gesture = useMemo(() => Gesture.Race(drag, Gesture.Tap().withTestId(`${id} tap`)
    .onBegin(() => { pressed.set(true); })
    .onFinalize(() => { pressed.set(false); })
    .onEnd((_event, success) => { if (success) scheduleOnRN(onOpen); })), [drag, id, pressed, onOpen]);
  const press = useAnimatedStyle(() => ({ transform: [{ scale: pressed.get() ? 0.95 : 1 }] }));
  const activate = (event: AccessibilityActionEvent) => { if (event.nativeEvent.actionName === 'activate') onOpen(); };
  return <GestureDetector gesture={gesture}>
    <Animated.View entering={plays ? grow : undefined} exiting={plays && id !== 'agent-bubble' ? shrink : undefined}>
      <Animated.View testID={id} accessible accessibilityRole="button" accessibilityLabel={label} accessibilityActions={[{ name: 'activate' }]} onAccessibilityAction={activate}
        style={[styles.bubble, press]}>
        <Frosted tone="toast" radius={HEIGHT / 2} style={StyleSheet.compose(styles.face, faceStyle)}>{children}</Frosted>
        {over}
      </Animated.View>
    </Animated.View>
  </GestureDetector>;
}

function PinnedFace({ pinned }: { pinned: PinnedSummary }) {
  const styles = useStyles(makeStyles);
  const theme = useTheme();
  const tasks = pinned.tasks;
  if (!tasks && !pinned.open) return <Icon name="pin" size={GLYPH} color={theme.textTertiary} />;
  return <View style={styles.segments}>
    {tasks && <>
      {tasks.in_progress > 0 && <PinnedCount id="working" count={tasks.in_progress} color={theme.working} mark="ring" />}
      {tasks.completed > 0 && <PinnedCount id="done" count={tasks.completed} color={theme.done} mark="tick" />}
      {tasks.cancelled > 0 && <PinnedCount id="cancelled" count={tasks.cancelled} color={theme.textTertiary} mark="cancel" />}
      {tasks.completed === 0 && tasks.cancelled === 0 && <PinnedCount id="pending" count={0} color={theme.textTertiary} mark={tasks.in_progress === 0 ? 'ring' : undefined} />}
      <View testID="pinned-bubble-total" style={styles.segment}>
        <Text style={[styles.segmentText, { color: theme.textTertiary }]}>/</Text>
        <Text numberOfLines={1} adjustsFontSizeToFit style={[styles.segmentText, { color: theme.text }]}>{tasks.total}</Text>
      </View>
    </>}
    {tasks && pinned.open > 0 && <View testID="pinned-bubble-separator" style={styles.separator} />}
    {pinned.open > 0 && <PinnedCount id="open" count={pinned.open} color={pinned.waiting ? theme.needs : theme.textSecondary} mark="pin" />}
  </View>;
}

function PinnedCount({ id, count, color, mark }: { id: string; count: number; color: string; mark?: IconName | 'ring' }) {
  const styles = useStyles(makeStyles);
  return <View testID={`pinned-bubble-${id}`} style={[styles.segment, !mark && styles.zeroProgress]}>
    {mark === 'ring' ? <View style={[styles.taskMark, { borderColor: color }]} /> : mark && <Icon name={mark} size={13} color={color} strokeWidth={2} />}
    <Text numberOfLines={1} adjustsFontSizeToFit style={[styles.segmentText, { color }]}>{count}</Text>
  </View>;
}

const AnimatedPath = Animated.createAnimatedComponent(Path);

/**
 * The working pill's orbit light (the desktop's glass_pill.rs `orbit`): one highlight in the
 * working color travels clockwise round the pill's edge every `ORBIT_MS`, drawn on the UI thread
 * from the shared clock. Reduce Motion, a covered screen or a paused clock leave the edge dark.
 */
function bubbleCount(styles: ReturnType<typeof makeStyles>, theme: ThemeTokens, testID: string, count: number) {
  return <View testID={testID} style={[styles.count, styles.quiet, { borderColor: theme.bg }]}>
    <Text style={[styles.countText, styles.quietText]}>{count}</Text>
  </View>;
}

function Orbit({ id, color, inset = 0 }: { id: string; color: string; inset?: number }) {
  const { time, active } = useMotion();
  const [width, setWidth] = useState(0);
  const segments = useMemo(() => width ? orbitSegments(width, HEIGHT, inset + EDGE / 2, ORBIT_SEGMENTS) : [], [width, inset]);
  const measure = useCallback((event: LayoutChangeEvent) => setWidth(event.nativeEvent.layout.width), []);
  return <View testID={`${id}-orbit`} pointerEvents="none" style={StyleSheet.absoluteFill} onLayout={measure}>
    {active && width > 0 && <Svg testID={`${id}-light`} width={width} height={HEIGHT}>
      {segments.map((segment, index) => <OrbitSegment key={index} d={segment.d} turn={segment.turn} time={time} color={color} />)}
    </Svg>}
  </View>;
}

function OrbitSegment({ d, turn, time, color }: { d: string; turn: number; time: SharedValue<number>; color: string }) {
  const lit = useAnimatedProps(() => ({ strokeOpacity: orbitLight(turn - (time.value % ORBIT_MS) / ORBIT_MS) }));
  return <AnimatedPath d={d} stroke={color} strokeWidth={EDGE} fill="none" animatedProps={lit} />;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  layer: { position: 'absolute', top: 0, right: 0, bottom: 0, left: 0, zIndex: 11 },
  block: { position: 'absolute', left: 0, top: 0, flexDirection: 'row', gap: BUBBLE_GAP },
  fromRight: { flexDirection: 'row-reverse' },
  bubble: { height: HEIGHT, borderRadius: HEIGHT / 2, ...NATIVE_SHADOW.float },
  face: { flex: 1, flexDirection: 'row', alignItems: 'center', gap: space.xs, paddingHorizontal: PAD },
  // The chat header's count badge, raised gray for objectives.
  count: { position: 'absolute', top: -4, right: -4, minWidth: size.badge, height: size.badge, borderRadius: size.badge / 2, borderWidth: 2, paddingHorizontal: 3, alignItems: 'center', justifyContent: 'center' },
  countText: { fontSize: font.badge, fontWeight: '600', fontVariant: ['tabular-nums'] },
  quiet: { backgroundColor: theme.surfaceRaise },
  quietText: { color: theme.textSecondary },
  ring: { ...StyleSheet.absoluteFill, borderRadius: HEIGHT / 2, borderWidth: EDGE },
  pinnedFace: { minWidth: HEIGHT, justifyContent: 'center', paddingHorizontal: space.sm },
  segments: { flexDirection: 'row', alignItems: 'center', gap: space.xs, flexShrink: 1 },
  segment: { flexDirection: 'row', alignItems: 'center', gap: space.xs, flexShrink: 1 },
  zeroProgress: { marginLeft: space.xs },
  segmentText: { fontSize: font.meta, fontWeight: '600', fontVariant: ['tabular-nums'], flexShrink: 1 },
  taskMark: { width: 11, height: 11, borderRadius: radius.pill, borderWidth: 1.5 },
  separator: { width: StyleSheet.hairlineWidth, height: font.meta, backgroundColor: theme.strokeControl },
});
