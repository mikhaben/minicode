import { createContext, forwardRef, memo, useCallback, useContext, useImperativeHandle, useLayoutEffect, useMemo, useRef, useState, type ReactNode, type Ref } from 'react';
import { StyleSheet, useWindowDimensions, View, type LayoutChangeEvent, type NativeScrollEvent, type NativeSyntheticEvent, type ScrollViewProps } from 'react-native';
import { KeyboardChatScrollView } from 'react-native-keyboard-controller';
import Animated, { Easing, Keyframe, useAnimatedStyle, useSharedValue, withTiming, type SharedValue } from 'react-native-reanimated';
import { scheduleOnRN } from 'react-native-worklets';
import { localDay } from '@minicode/core';
import { createFeedLinkViewport, FeedLinkVisibility } from '@minicode/ui-native';
import { whenIdle } from '../data/storeKit';
import { useMotionPlays } from '../motion/MotionProvider';
import { motion, size, space } from '../theme/type';
import { FrostedPill } from '../ui/FrostedPill';
import { StateView } from '../ui/StateView';
import { traceOpen } from '../app/openTrace';
import { AgentReports } from './AgentReport';
import { AgentReportContext, TurnAgents } from './AgentRows';
import { AgentTurn } from './AgentTurn';
import { AnsweredQuestionsContext, StickyAnswersBefore } from './AnsweredQuestion';
import { DaySeparator } from './DaySeparator';
import { TRANSCRIPT_GUTTER } from './markdownNodes';
import { RequestCard } from './RequestCard';
import { TurnLine } from './TurnLine';
import { openRequest, type AgentTurnView, type Turn } from './turns';
import { UserTurn } from './UserTurn';
import { feedTurnKey, type FeedTurn } from './agentMessageTurns';
import { PendingAgentDiscard } from './PendingAgentMessages';


/** Transcript dock and keyboard inputs (D41); the scroll component consumes freeze and offset. */
export type ChatScrollInputs = { composerHeight: SharedValue<number>; badgeRoom: SharedValue<number>; freeze: SharedValue<boolean>; offset: number };
const ChatScrollContext = createContext<ChatScrollInputs | undefined>(undefined);

/**
 * The only keyboard-inset owner (PC-19): lifts the transcript with the keyboard only when it is at
 * the end and stays still while a sheet is open. The end spacer reserves the composer band.
 */
const ChatScroll = forwardRef<Animated.ScrollView, ScrollViewProps>(function ChatScroll(props, ref) {
  const inputs = useContext(ChatScrollContext);
  return <KeyboardChatScrollView {...props} ref={ref} keyboardLiftBehavior="whenAtEnd" freeze={inputs?.freeze} offset={inputs?.offset} />;
});

/** Every turn ends with this gap, the last one too, which keeps it the same distance above the composer. */
const TURN_GAP = 10;
/** Each turn's room above it: 24 pt between turns in all. The last turn keeps its distance to the composer. */
const TURN_SPACE = 14;
/** The last turn's extra room above the composer, on top of its own gap: 27 pt in all, the owner's pick. */
const END_GAP = 17;
/** Jump to latest shows once the end is more than this share of the screen away. */
const JUMP_AFTER = 0.5;
/**
 * The window starts with the latest turns that fill one screen, so the first frame lays out only
 * what shows. It then grows a page at a time, a frame apart, until the content is two screens tall
 * (one screen of history above the end, ready for a flick up), and again whenever a scroll comes
 * within a screen of its top.
 */
const PAGE_TURNS = 8;
const MAX_TOP_UPS = 3;
const FOLLOWED_SCREENS_KEPT = 4;
const FOLLOWED_SCREENS_BEFORE_RELEASE = 8;
/**
 * A turn's height guessed from its text, only to size the first window of a turn not laid out
 * before: body text is 16 pt at about 7.5 pt a glyph, so about 40 glyphs on a line inside a bubble
 * or the gutters, 24 pt a line, and about 60 pt of header, actions and gap per turn. A wrong guess
 * only changes how many turns the first frame draws; the window still grows to fill.
 */
const GLYPHS_PER_LINE = 40, LINE_HEIGHT = 24, TURN_CHROME = 60;
function guessHeight(turn: Turn): number {
  return TURN_CHROME + Math.ceil(turn.copyText.length / GLYPHS_PER_LINE) * LINE_HEIGHT;
}
/** How many of the latest turns fill `height`, by measured height where known: at least one. */
function turnsToFill(turns: readonly Turn[], height: number, heights?: ReadonlyMap<string, number>): number {
  let filled = 0, count = 0;
  for (let index = turns.length - 1; index >= 0 && filled < height; index--) { filled += heights?.get(turns[index]!.id) ?? guessHeight(turns[index]!); count++; }
  return Math.max(1, count);
}
function pageTurnsToAdd(turns: readonly Turn[], start: number, budget: number, heights?: ReadonlyMap<string, number>): number {
  if (start <= 0) return 0;
  let filled = 0, count = 0;
  for (let index = start - 1; index >= 0 && count < PAGE_TURNS && filled < budget; index--) {
    filled += heights?.get(turns[index]!.id) ?? guessHeight(turns[index]!);
    count++;
  }
  return Math.max(1, count);
}
/** Content within a point of the bottom counts as the end, for following and for Jump. */
const END_SLOP = 1;
/**
 * Where an offset outside the content belongs, or undefined when it is inside. iOS keeping a
 * visible turn in place adds that turn's move to the offset with no clamp, so a turn moving up
 * while short content sits at the bottom left a blank band above it, and a remount could leave the
 * whole transcript above the screen until the keyboard set the offset (owner report 2026-10-29).
 */
export function offsetInBounds({ contentOffset, contentSize, layoutMeasurement, contentInset }: Pick<NativeScrollEvent, 'contentOffset' | 'contentSize' | 'layoutMeasurement'> & { contentInset?: NativeScrollEvent['contentInset'] }): number | undefined {
  const top = contentInset?.top ? -contentInset.top : 0;
  const end = Math.max(top, contentSize.height - layoutMeasurement.height + (contentInset?.bottom ?? 0));
  if (contentOffset.y < top - END_SLOP) return top;
  if (contentOffset.y > end + END_SLOP) return end;
  return undefined;
}
/**
 * The open's fade-in: the owner's "small fade" (2026-10-13), approved as a starting value to tune
 * on the device; t3code fades new rows over 140 to 220 ms (ThreadFeed.tsx:260-262, 1188).
 */
const FADE_MS = 200;
/**
 * Shows the transcript whole once its fade had three times its length to end (policy): an owner
 * report (2026-10-29) had a reopened running chat blank until the keyboard opened.
 */
const FADE_DEADLINE_MS = 3 * FADE_MS;
/**
 * A view's frame in its parent as this commit laid it out: Fabric answers `measure` at once, so a
 * layout effect reads it before the first frame. Undefined where nothing answers (Jest's mocks).
 */
function frameOf(view: View | null | undefined): { y: number; height: number } | undefined {
  let frame: { y: number; height: number } | undefined;
  view?.measure((_x, y, _width, height) => { frame = { y, height }; });
  return frame;
}

export type TranscriptHandle = { followLatest: () => void; reveal: (turnId: string) => void };

export function liveTurn(turns: readonly Turn[]): AgentTurnView | undefined {
  const last = turns.findLast(turn => turn.kind === 'agent');
  if (last?.kind !== 'agent') return undefined;
  return last.state === 'running' || last.background ? last : undefined;
}

/**
 * The session's first message and every message sent on a new local day after the previous one,
 * with when they were sent. A reply shares its message's time, so only messages, compactions,
 * which are sent as one, and wakes, which have no message, start days. It reads the whole session, not the rendered window, so
 * growing the window never adds or moves a separator.
 */
function dayStarts(turns: readonly Turn[]): ReadonlyMap<string, number> {
  const starts = new Map<string, number>();
  let previous: number | undefined;
  for (const turn of turns) {
    const at = turn.kind === 'user' ? turn.block.startedAt ?? turn.block.acceptedAt ?? turn.block.dispatchedAt : !turn.continuation && (turn.compact || turn.wake) ? turn.startedAt : undefined;
    if (at == null) continue;
    const day = localDay(at);
    if (day !== previous) starts.set(turn.id, at);
    previous = day;
  }
  return starts;
}

/**
 * Whether `turn` is part of a running turn that a steer split: the steer, or the reply part after
 * it. Those appear in place without an entrance: one entering while the turn around it streams and
 * the composer's queue changes drew over the reply above it (owner report 2026-10-29).
 */
function steerSplit(turn: Turn, next: Turn | undefined): boolean {
  return turn.kind === 'agent' ? !!turn.continuation : next?.kind === 'agent' && !!next.continuation;
}

/** Whether `turn` shows message block `blockId`: a user message, or any block of an agent turn. */
function holds(turn: Turn, blockId: string): boolean {
  return turn.kind === 'user' ? turn.block.id === blockId : turn.blocks.some(block => block.id === blockId);
}

function anchorBlockId(turn: FeedTurn): string | undefined {
  return turn.kind === 'user' ? turn.block.id : turn.blocks[0]?.id;
}

function turnAnchor(turn: FeedTurn): { key: string; blockId?: string } {
  return { key: feedTurnKey(turn), blockId: anchorBlockId(turn) };
}

/**
 * A message's entrance (mockup `bpop`, app.css:244-245): from 85% and 6 pt low to its place, out of
 * its bottom-right corner, with the pop's overshoot. The bubble is opaque, so its fade never
 * animates on or over blur (PC-10).
 */
const MESSAGE_ENTER = new Keyframe({
  0: { opacity: 0, transform: [{ scale: 0.85 }, { translateY: 6 }] },
  100: { opacity: 1, transform: [{ scale: 1 }, { translateY: 0 }], easing: Easing.bezier(motion.pop[0], motion.pop[1], motion.pop[2], motion.pop[3]) },
}).duration(motion.bubble);
/** A reply's entrance, monocode's `prompt-turn-reveal` (index.css:1222-1232): 10 pt up into place as it fades in. */
const REPLY_ENTER = new Keyframe({
  0: { opacity: 0, transform: [{ translateY: 10 }] },
  100: { opacity: 1, transform: [{ translateY: 0 }], easing: Easing.bezier(motion.ease[0], motion.ease[1], motion.ease[2], motion.ease[3]) },
}).duration(motion.reveal);

/**
 * One turn; `day` puts the day it starts above it, inside the row, so the row's measured height
 * includes it. A turn that `enters` plays its entrance as it mounts. An agent's report heads the
 * reply it started on the agents' side (D237), less reports whose senders have rows anywhere in
 * the feed; with none left, the turn takes no room.
 */
const TurnRow = memo(function TurnRow({ turn, editable, noteId, day, enters, endsWith, onLayout, onMeasure, onRow, onLinkLayout, links }: {
  turn: FeedTurn; editable: boolean; noteId?: string; day?: number; enters: boolean; endsWith?: string; onLayout?: (event: LayoutChangeEvent) => void; onMeasure?: (id: string, height: number) => void;
  onRow: (id: string, view: View | null) => void;
  onLinkLayout: (id: string, event: LayoutChangeEvent) => void;
  links: ReturnType<typeof createFeedLinkViewport>;
}) {
  const rowed = useContext(AgentReportContext)?.rowed;
  const hasAnswers = useContext(AnsweredQuestionsContext)?.has(turn.id);
  const reports = turn.kind === 'user' && !turn.packet && turn.envelope?.kind === 'report' && turn.block.agentMessages
    ? rowed ? turn.block.agentMessages.filter(message => !rowed.has(message.from)) : turn.block.agentMessages : undefined;
  const room = hasAnswers || day !== undefined || (turn.kind === 'agent'
    ? !turn.continues || turn.parts.length > 0 || turn.blocks.some(block => block.role === 'system' && block.questionAnswer) || (!turn.continuation && !!(turn.compact || turn.wake))
    : !reports || reports.length > 0);
  const user = turn.kind === 'user' && !reports;
  const ownUser = user && !turn.packet && !turn.envelope;
  const linkVisibility = useMemo(() => links.row(turn.id), [links, turn.id]);
  const ref = useCallback((view: View | null) => { onRow(turn.id, view); return () => onRow(turn.id, null); }, [onRow, turn.id]);
  return <View ref={ref} style={room && styles.item}
    onLayout={event => { onMeasure?.(turn.id, event.nativeEvent.layout.height); onLinkLayout(turn.id, event); onLayout?.(event); }} testID={`turn:${turn.id}`}>
    <FeedLinkVisibility value={linkVisibility}><Animated.View testID={`enter:${turn.id}`} entering={enters ? user ? MESSAGE_ENTER : REPLY_ENTER : undefined} style={ownUser && styles.fromCorner}>
      {day !== undefined && <DaySeparator at={day} />}
      {hasAnswers && <StickyAnswersBefore anchor={turn.id} />}
      {turn.kind === 'agent' ? room
        ? <AgentTurn turn={turn} noteId={noteId} {...(endsWith === undefined ? {} : { inStepWith: endsWith })} />
        : <TurnAgents turnId={turn.id} style={styles.item} />
        : reports ? reports.length > 0 && <AgentReports messages={reports} />
        : <><UserTurn turn={turn} editable={editable} />
          {turn.packet?.discard && <View style={styles.packetDiscard}><PendingAgentDiscard {...turn.packet.discard} showLabel={false} /></View>}
          {!turn.packet?.pending && <TurnAgents turnId={turn.id} />}</>}
    </Animated.View></FeedLinkVisibility>
  </View>;
});

/**
 * The conversation (R4), opening at the bottom (PC-6). It renders a window of the latest turns that
 * grows upward as you scroll; the list keeps what it has shown, and iOS keeps the visible turns in
 * place as earlier ones are added above. The follow latch stays explicit (R7): a drag pauses
 * following and shows Jump to latest; settling at the end, Jump, or an accepted send resume it;
 * while following, each content size change scrolls to the end. With a `target` block (a note's
 * source, D63) it opens on that message instead, following paused until Jump to latest; when the
 * live conversation no longer has the message it opens at the latest turn with `onTargetGone`.
 *
 * It is in place before its first frame: Fabric lays out during the commit, so a layout effect
 * reads the window's rows, adds earlier turns until they fill the screen, and scrolls to the end
 * or the target message; that scroll runs behind the mount in the same rendering update. It then
 * fades in once, and only after that does the window grow, a page per idle moment, to two
 * screens, so the growth never competes with the fade. `heights` keeps the session's measured
 * turn heights, so a chat opened again draws the right first window instead of a guessed one.
 * The session's first message and a message sent on a new day carry
 * that day above them, inside their row. `footer` follows the last turn, or leads an empty chat, such as the chat's requests from its agents;
 * the request the last turn waits on comes after it, last until it is decided.
 */
function TranscriptView({ sessionId, turns, editableId, notes, inputs, headerInset, target, synced = true, onTargetGone, heights, footer, sent, hasOlder = false, loadingOlder = false, onLoadOlder, ref }: {
  sessionId: string; turns: readonly FeedTurn[]; editableId?: string; notes: ReadonlyMap<string, string>; inputs: ChatScrollInputs; headerInset: number;
  heights?: Map<string, number>; footer?: ReactNode;
  /** The turn of a message this phone is sending: the transcript follows it to the end with an eased scroll. */
  sent?: string;
  /** Whether the turns are live; a target missing from a cached, not yet synced conversation may still arrive. */
  target?: string; synced?: boolean; onTargetGone?: () => void;
  hasOlder?: boolean; loadingOlder?: boolean; onLoadOlder?: () => void;
  ref?: Ref<TranscriptHandle>;
}) {
  const list = useRef<Animated.ScrollView>(null);
  const following = useRef(target === undefined);
  const dragging = useRef(false);
  /** A fling or a bounce runs; its offsets may leave the content on their way back. */
  const momentum = useRef(false);
  const atEnd = useRef(false);
  const viewport = useRef(0);
  const contentHeight = useRef(0);
  /** The offset and insets of the latest scroll. */
  const scrolled = useRef<{ y: number; height: number; inset?: NativeScrollEvent['contentInset'] }>({ y: 0, height: 0 });
  const [showJump, setShowJump] = useState(target !== undefined);
  const [pendingTarget, setPendingTarget] = useState(target);
  // The window is anchored on its first turn, so turns streaming in at the end never push one out at the top.
  const { height: screen } = useWindowDimensions();
  const [first, setFirst] = useState<{ key: string; blockId?: string } | undefined>(() => {
    const fill = Math.max(0, turns.length - turnsToFill(turns, screen, heights));
    const at = target === undefined ? -1 : turns.findIndex(turn => holds(turn, target));
    const turn = turns[at >= 0 ? Math.min(at, fill) : fill];
    return turn && turnAnchor(turn);
  });
  const foundKey = first === undefined ? -1 : turns.findIndex(turn => feedTurnKey(turn) === first.key);
  const found = foundKey >= 0
    ? foundKey
    : first?.blockId !== undefined
      ? turns.findIndex(turn => holds(turn, first.blockId!))
      : -1;
  const start = found >= 0 ? found : Math.max(0, turns.length - turnsToFill(turns, screen, heights));
  // A chat that opened empty, or lost its first turn to an edit, anchors again right away, so a
  // streaming reply's growing guess never moves the start and unmounts turns above.
  const anchorTurn = turns[start];
  const anchor = anchorTurn && turnAnchor(anchorTurn);
  if (foundKey < 0 && anchor !== undefined && anchor.key !== first?.key) setFirst(anchor);
  const shown = start === 0 ? turns : turns.slice(start);
  const more = start > 0;
  // The window's first turn at the last content size: a commit that starts earlier adds turns above.
  const [sizedFirst, setSizedFirst] = useState<string | undefined>(undefined);
  const sizedFirstRef = useRef<string | undefined>(undefined);
  const pendingGrow = useRef<string | undefined>(undefined);
  const firstShown = shown[0]?.id;
  const open = useMemo(() => openRequest(turns), [turns]);
  const days = useMemo(() => dayStarts(turns), [turns]);
  const latestTurns = useRef(turns);
  const latestStart = useRef(start);
  const latestFirstShown = useRef(firstShown);
  const latestScreen = useRef(screen);
  const [releasedHeight, setReleasedHeight] = useState(0);
  const endPadding = useRef(releasedHeight);
  useLayoutEffect(() => {
    latestTurns.current = turns;
    latestStart.current = start;
    latestFirstShown.current = firstShown;
    latestScreen.current = screen;
    endPadding.current = releasedHeight;
  });
  const grow = useRef<number | undefined>(undefined);
  /** Adds a page of earlier turns on the next frame, once per frame. */
  const growWindow = useCallback(() => {
    if (grow.current !== undefined) return;
    if (sizedFirstRef.current !== undefined && pendingGrow.current !== undefined && pendingGrow.current === latestFirstShown.current) return;
    grow.current = requestAnimationFrame(() => {
      grow.current = undefined;
      if (sizedFirstRef.current !== undefined && pendingGrow.current !== undefined && pendingGrow.current === latestFirstShown.current) return;
      const add = pageTurnsToAdd(latestTurns.current, latestStart.current, Math.max(viewport.current, latestScreen.current), heights);
      if (add <= 0) return;
      traceOpen(sessionId, 'growth (scroll)', `+${add} turns`);
      const turn = latestTurns.current[Math.max(0, latestStart.current - add)];
      if (turn) {
        if (sizedFirstRef.current !== undefined) pendingGrow.current = turn.id;
        setFirst(turnAnchor(turn));
      }
    });
  }, [sessionId, heights]);
  useLayoutEffect(() => () => { if (grow.current !== undefined) cancelAnimationFrame(grow.current); }, []);

  /**
   * A sent message's or Jump's scroll eases to the end, and growth while it runs retargets it rather than
   * jumping; the scroll's end, or a drag, returns to pinning the end at once, as streaming does.
   */
  const easing = useRef(false);
  const scrollEnd = useCallback(() => {
    if (dragging.current || momentum.current) return;
    if (endPadding.current > 0) {
      const end = contentHeight.current - endPadding.current - viewport.current + (scrolled.current.inset?.bottom ?? 0);
      list.current?.scrollTo({ y: Math.max(0, end), animated: easing.current });
    } else list.current?.scrollToEnd({ animated: easing.current });
  }, []);
  useLayoutEffect(() => {
    if (sent === undefined) return;
    following.current = true; dragging.current = false; momentum.current = false; easing.current = true;
  }, [sent]);
  // Turns there when the chat opened, and earlier ones the window adds, appear in place; a turn that arrives later enters.
  const [historyFloor, setHistoryFloor] = useState<{ opened: ReadonlySet<string>; earliestBlock?: string }>(() => ({
    opened: new Set(turns.map(turn => turn.id)),
    earliestBlock: turns[0] ? anchorBlockId(turns[0]) : undefined,
  }));
  let opened = historyFloor.opened;
  if (turns.length > 0 && historyFloor.earliestBlock !== undefined) {
    const earliestIndex = turns.findIndex(turn => holds(turn, historyFloor.earliestBlock!));
    if (earliestIndex > 0 || (earliestIndex === 0 && !historyFloor.opened.has(turns[0]!.id))) {
      const nextOpened = new Set(historyFloor.opened);
      for (let index = 0; index <= earliestIndex; index++) nextOpened.add(turns[index]!.id);
      opened = nextOpened;
      setHistoryFloor({ opened: nextOpened, earliestBlock: anchorBlockId(turns[0]!) });
    }
  }
  const plays = useMotionPlays();
  const frame = useRef<View>(null);
  const rows = useRef(new Map<string, View>());
  const linkRows = useRef(new Map<string, { y: number; height: number }>());
  const [links] = useState(createFeedLinkViewport);
  const onRow = useCallback((id: string, view: View | null) => {
    if (view) rows.current.set(id, view);
    else { rows.current.delete(id); linkRows.current.delete(id); }
  }, []);
  /** In place, at its end or its target message; it fades in once, from its first frame. */
  const placed = useRef(false);
  const fade = useSharedValue(0);
  /** The open's fade has ended, so the window may grow in the background. */
  const faded = useRef(false);
  const deadline = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  /**
   * The fade has ended or missed its deadline: the transcript shows whole at an opacity React owns.
   * Reanimated 4.5 drops a settled animation's props two seconds after it ends and copies them back
   * into React only for the views its garbage collector tracks (PropsRegistryGarbageCollector,
   * AnimatedPropsRegistry::getUpdatesOlderThanTimestamp). Left to the animated style, the resting
   * opacity was lost on the owner's iPhone and the next native update showed the fade's first value, 0.
   */
  const [whole, setWhole] = useState(false);
  useLayoutEffect(() => () => clearTimeout(deadline.current), []);
  const measure = useCallback((id: string, height: number) => { heights?.set(id, height); }, [heights]);
  /** Whether the turns fit on the screen, by the latest content size (MAINTAIN). */
  const [fits, setFits] = useState(true);
  // Before the first content size, a window with earlier turns is taken to overflow.
  const anchored = sizedFirst === undefined ? more : firstShown !== sizedFirst || !fits;
  const idle = useRef(false);
  /** Adds a page of earlier turns when the JS thread is next idle, after the fade, until the content is two screens tall. */
  const growIdle = useCallback(() => {
    if (!faded.current || idle.current) return;
    idle.current = true;
    whenIdle(() => {
      idle.current = false;
      if (latestStart.current <= 0 || contentHeight.current >= 2 * viewport.current) return;
      const add = pageTurnsToAdd(latestTurns.current, latestStart.current, Math.max(viewport.current, latestScreen.current), heights);
      if (add <= 0) return;
      traceOpen(sessionId, 'growth', `+${add} turns`);
      setFirst(turnAnchor(latestTurns.current[Math.max(0, latestStart.current - add)]!));
    });
  }, [sessionId, heights]);
  const sized = useRef<{ turns: readonly Turn[]; height: number } | undefined>(undefined);
  const releasing = useRef(false);
  const releaseIdle = useCallback(() => {
    if (releasing.current) return;
    releasing.current = true;
    whenIdle(() => {
      releasing.current = false;
      const moving = dragging.current || momentum.current || easing.current || grow.current !== undefined || pendingGrow.current !== undefined;
      const endShown = atEnd.current && Math.abs(scrolled.current.height - (sized.current?.height ?? 0)) <= END_SLOP;
      if (!faded.current || !following.current || moving || endPadding.current > 0 || !endShown) return;
      const all = latestTurns.current, rowOf = (index: number) => linkRows.current.get(all[index]!.id);
      const oldest = rowOf(latestStart.current), latest = rowOf(all.length - 1);
      if (!oldest || !latest) return;
      const end = latest.y + latest.height;
      if (end - oldest.y <= FOLLOWED_SCREENS_BEFORE_RELEASE * viewport.current) return;
      let from = latestStart.current, height = 0;
      for (let row = rowOf(from); row && from < all.length - 1 && row.y + row.height <= end - FOLLOWED_SCREENS_KEPT * viewport.current; row = rowOf(from)) {
        height = row.y + row.height - oldest.y;
        from++;
      }
      if (height < viewport.current) return;
      const released = all.slice(latestStart.current, from);
      traceOpen(sessionId, 'release', `-${released.length} turns`);
      setHistoryFloor(floor => ({ ...floor, opened: new Set([...floor.opened, ...released.map(turn => turn.id)]) }));
      setFirst(turnAnchor(all[from]!));
      setReleasedHeight(height);
    });
  }, [sessionId]);
  const onFaded = useCallback(() => { faded.current = true; setWhole(true); traceOpen(sessionId, 'fade end'); growIdle(); }, [sessionId, growIdle]);
  const followLatest = useCallback(() => {
    following.current = true; dragging.current = false; momentum.current = false; setShowJump(false);
    scrollEnd();
  }, [scrollEnd]);
  const revealing = useRef<string | undefined>(undefined);
  const [revealed, setRevealed] = useState(0);
  const reveal = useCallback((turnId: string) => {
    const index = latestTurns.current.findIndex(turn => turn.id === turnId);
    if (index < 0) return;
    following.current = false; dragging.current = false; easing.current = false;
    revealing.current = turnId;
    if (index < latestStart.current) setFirst(turnAnchor(latestTurns.current[index]!));
    setShowJump(true);
    setRevealed(count => count + 1);
  }, []);
  useImperativeHandle(ref, () => ({ followLatest, reveal }), [followLatest, reveal]);
  const settle = useCallback(() => {
    dragging.current = false; easing.current = false;
    if (atEnd.current) { following.current = true; setShowJump(false); }
    if (endPadding.current > 0) scrollEnd();
  }, [scrollEnd]);
  /**
   * A scroll this view makes without animation also reports a momentum end, with no begin (RN 0.86
   * RCTScrollViewComponentView scrollToOffset); one that lands during a drag leaves the drag alone,
   * so a follow scroll issued just before the finger came down cannot resume following under it.
   */
  const onMomentumScrollEnd = useCallback(() => {
    if (dragging.current && !momentum.current) return;
    momentum.current = false;
    settle();
  }, [settle]);
  const flushLinkVisibility = useCallback(() => {
    if (!placed.current) return;
    const top = scrolled.current.y;
    const bottom = top + viewport.current;
    const visible: string[] = [];
    for (const [id, row] of linkRows.current) {
      if (row.y < bottom && row.y + row.height > top) visible.push(id);
    }
    links.show(visible);
  }, [links]);
  const linkFrame = useRef<number | undefined>(undefined);
  useLayoutEffect(() => () => { if (linkFrame.current !== undefined) cancelAnimationFrame(linkFrame.current); }, []);
  const scheduleLinkVisibility = useCallback(() => {
    if (!placed.current || linkFrame.current !== undefined) return;
    linkFrame.current = requestAnimationFrame(() => {
      linkFrame.current = undefined;
      flushLinkVisibility();
    });
  }, [flushLinkVisibility]);
  const onLinkLayout = useCallback((id: string, event: LayoutChangeEvent) => {
    linkRows.current.set(id, event.nativeEvent.layout);
    scheduleLinkVisibility();
  }, [scheduleLinkVisibility]);
  const track = useCallback((y: number, height: number, view: number) => {
    const fromEnd = height - y - view;
    atEnd.current = fromEnd <= END_SLOP;
    // A small drag near the end is not lost: Jump waits until the end is half a screen away.
    if (!following.current) setShowJump(fromEnd > view * JUMP_AFTER);
  }, []);
  const onScroll = useCallback((event: NativeSyntheticEvent<NativeScrollEvent>) => {
    const { contentOffset, contentSize, layoutMeasurement, contentInset } = event.nativeEvent;
    if (contentSize.height !== contentHeight.current) {
      contentHeight.current = contentSize.height;
      pendingGrow.current = undefined;
    }
    scrolled.current = { y: contentOffset.y, height: contentSize.height, inset: contentInset };
    scheduleLinkVisibility();
    track(contentOffset.y, contentSize.height - endPadding.current, layoutMeasurement.height);
    if (endPadding.current > 0) {
      const releaseMounted = contentSize.height - contentOffset.y - layoutMeasurement.height > endPadding.current / 2;
      if (releaseMounted) setReleasedHeight(0);
      else scrollEnd();
    } else if (following.current && atEnd.current && contentSize.height > FOLLOWED_SCREENS_BEFORE_RELEASE * layoutMeasurement.height) releaseIdle();
    if (placed.current && contentOffset.y < layoutMeasurement.height) {
      if (more) growWindow();
      else if (hasOlder && !loadingOlder) onLoadOlder?.();
    }
    if (dragging.current || momentum.current) return;
    const bounded = offsetInBounds(event.nativeEvent);
    if (bounded !== undefined) list.current?.scrollTo({ y: bounded, animated: false });
  }, [more, hasOlder, loadingOlder, onLoadOlder, growWindow, releaseIdle, scrollEnd, track, scheduleLinkVisibility]);
  /**
   * The same bound when only the content or the viewport changed: iOS keeps the offset as either
   * shrinks under it and sends no scroll event (RN 0.86 RCTEnhancedScrollView
   * preserveContentOffsetWithBlock), so a feed scrolled up stayed past its end, blank, with a stale Jump.
   */
  const keepInContent = useCallback(() => {
    if (following.current || dragging.current || momentum.current || !viewport.current || !contentHeight.current) return;
    const { y, inset } = scrolled.current;
    const bounded = offsetInBounds({ contentOffset: { x: 0, y }, contentSize: { width: 0, height: contentHeight.current }, layoutMeasurement: { width: 0, height: viewport.current }, ...(inset ? { contentInset: inset } : {}) });
    if (bounded === undefined) return;
    scrolled.current = { y: bounded, height: contentHeight.current, ...(inset ? { inset } : {}) };
    list.current?.scrollTo({ y: bounded, animated: false });
    track(bounded, contentHeight.current, viewport.current);
  }, [track]);
  const onContentSizeChange = useCallback((_width: number, height: number) => {
    // Settled, the same turns at a new height: something moved on screen without new content.
    if (faded.current && sized.current?.turns === latestTurns.current && !idle.current && grow.current === undefined && sized.current.height !== height) {
      traceOpen(sessionId, 'jump while settled', `${height - sized.current.height}pt`);
    }
    sized.current = { turns: latestTurns.current, height };
    contentHeight.current = height;
    sizedFirstRef.current = latestFirstShown.current;
    pendingGrow.current = undefined;
    setSizedFirst(latestFirstShown.current);
    if (viewport.current) setFits(height <= viewport.current + END_SLOP);
    if (more && height < 2 * viewport.current) growIdle();
    if (following.current && !dragging.current && !momentum.current) scrollEnd();
    else keepInContent();
  }, [sessionId, more, growIdle, scrollEnd, keepInContent]);
  /** Opens on the target message once its row is laid out, where its frame could not be read before the first frame. */
  const onTargetLayout = useCallback((event: LayoutChangeEvent) => {
    setPendingTarget(undefined);
    list.current?.scrollTo({ y: event.nativeEvent.layout.y, animated: false });
  }, []);
  const targetId = pendingTarget === undefined ? undefined : turns.find(turn => holds(turn, pendingTarget))?.id;
  /**
   * Places the transcript before its first frame (D63's target message, else the end): Fabric has
   * laid this commit out, so `measure` answers at once, and a scroll issued here runs right after
   * the mount. A window whose rows leave room above them grows first, in this same task, so the
   * first frame is full. A target message that arrives later is scrolled to the same way.
   */
  const topUps = useRef(0);
  useLayoutEffect(() => {
    if (!turns.length || (placed.current && targetId === undefined)) return;
    if (!placed.current) traceOpen(sessionId, 'transcript commit', `${shown.length} turns`);
    const index = targetId === undefined ? -1 : turns.findIndex(turn => turn.id === targetId);
    // eslint-disable-next-line react-hooks/set-state-in-effect -- measuring the committed layout and correcting it before the frame is what a layout effect is for
    if (index >= 0 && index < start) { setFirst(turnAnchor(turns[index]!)); return; }
    const view = frameOf(frame.current);
    if (view) viewport.current = view.height;
    if (index >= 0) {
      const row = frameOf(rows.current.get(targetId!));
      if (row) { setPendingTarget(undefined); list.current?.scrollTo({ y: row.y, animated: false }); traceOpen(sessionId, 'placement scroll', `target, ${shown.length} turns`); }
    } else {
      const top = frameOf(rows.current.get(firstShown!))?.y;
      if (top !== undefined && start > 0 && top > headerInset + END_SLOP && topUps.current < MAX_TOP_UPS) {
        topUps.current += 1;
        const add = turnsToFill(turns.slice(0, start), top - headerInset, heights);
        traceOpen(sessionId, 'top-up', `+${add} turns for ${Math.round(top - headerInset)}pt`);
        setFirst(turnAnchor(turns[Math.max(0, start - add)]!));
        return;
      }
      scrollEnd();
      traceOpen(sessionId, 'placement scroll', `end, ${shown.length} turns`);
    }
    if (placed.current) return;
    placed.current = true;
    flushLinkVisibility();
    traceOpen(sessionId, 'fade start');
    fade.set(withTiming(1, { duration: FADE_MS }, finished => { 'worklet'; if (finished) scheduleOnRN(onFaded); }));
    deadline.current = setTimeout(() => {
      if (faded.current) return;
      traceOpen(sessionId, 'fade deadline');
      onFaded();
    }, FADE_DEADLINE_MS);
  }, [sessionId, shown.length, turns, targetId, start, firstShown, headerInset, heights, scrollEnd, fade, onFaded, flushLinkVisibility]);
  useLayoutEffect(() => {
    const turnId = revealing.current;
    if (turnId === undefined || !rows.current.has(turnId)) return;
    revealing.current = undefined;
    const row = frameOf(rows.current.get(turnId));
    list.current?.scrollTo({ y: Math.max(0, (row?.y ?? 0) - headerInset), animated: true });
  }, [revealed, start, headerInset]);
  useLayoutEffect(() => { if (releasedHeight > 0) scrollEnd(); }, [releasedHeight, scrollEnd]);
  const wasLoadingOlder = useRef(false);
  useLayoutEffect(() => {
    const finished = wasLoadingOlder.current && !loadingOlder;
    wasLoadingOlder.current = loadingOlder;
    if (finished && start > 0 && placed.current && viewport.current > 0 && scrolled.current.y < viewport.current) growWindow();
  }, [loadingOlder, start, growWindow]);
  const live = useMemo(() => liveTurn(turns), [turns]);
  const endId = turns.at(-1)?.id;
  const firstTurnId = turns[0]?.id;
  const lastTargetLoad = useRef<string | undefined>(undefined);
  useLayoutEffect(() => {
    if (pendingTarget === undefined || targetId !== undefined || turns.length === 0 || !hasOlder || loadingOlder) return;
    const key = `${pendingTarget}\n${firstTurnId ?? ''}`;
    if (lastTargetLoad.current === key) return;
    lastTargetLoad.current = key;
    onLoadOlder?.();
  }, [pendingTarget, targetId, turns.length, hasOlder, loadingOlder, firstTurnId, onLoadOlder]);
  const gone = pendingTarget !== undefined && targetId === undefined && turns.length > 0 && synced && !hasOlder && !loadingOlder;
  const goneShown = useRef(false);
  useLayoutEffect(() => {
    if (!gone || goneShown.current) return;
    goneShown.current = true;
    followLatest();
    onTargetGone?.();
  }, [gone, onTargetGone, followLatest]);

  // The dock space is the last child, so the composer band never covers the latest turn; short
  // content sits on it at the bottom.
  const dockSpace = useAnimatedStyle(() => ({ height: inputs.composerHeight.value + inputs.badgeRoom.value + END_GAP }));
  // Above the dock's blur fade, so the arrow stays sharp.
  const jump = useAnimatedStyle(() => ({ bottom: inputs.composerHeight.value + size.fade + space.sm }));
  // The fade is on the list, not the frame: the frame also holds the frosted Jump pill (D51).
  const fadeIn = useAnimatedStyle(() => ({ opacity: fade.value }));
  return <ChatScrollContext.Provider value={inputs}>
    <View ref={frame} testID="transcript-frame" style={styles.container}>
      {turns.length ? <Animated.View testID="transcript-fade" style={[styles.container, whole ? styles.whole : fadeIn]}><ChatScroll ref={list} testID="transcript" maintainVisibleContentPosition={anchored ? MAINTAIN : undefined}
        contentContainerStyle={[styles.content, { paddingTop: headerInset, paddingBottom: releasedHeight || undefined }]} keyboardShouldPersistTaps="handled" keyboardDismissMode="interactive"
        onLayout={event => { viewport.current = event.nativeEvent.layout.height; keepInContent(); scheduleLinkVisibility(); }} onContentSizeChange={onContentSizeChange}
        onScroll={onScroll} scrollEventThrottle={16}
        onScrollBeginDrag={() => { dragging.current = true; following.current = false; easing.current = false; }}
        onScrollEndDrag={event => { if (!event.nativeEvent.velocity?.y) settle(); }}
        onMomentumScrollBegin={() => { momentum.current = true; }} onMomentumScrollEnd={onMomentumScrollEnd}>
        {shown.map((turn, index) => {
          const packet = turn.kind === 'user' ? turn.packet : undefined;
          return <TurnRow key={feedTurnKey(turn)} turn={turn} editable={turn.id === editableId} day={days.get(turn.id)} enters={plays && !packet && !opened.has(turn.id) && !steerSplit(turn, shown[index + 1])} {...(turn.id === endId && !live ? { endsWith: sessionId } : {})}
            noteId={turn.kind === 'agent' && turn.noteBlockId ? notes.get(turn.noteBlockId) : undefined}
            {...(turn.id === targetId ? { onLayout: onTargetLayout } : {})}
            {...(heights ? { onMeasure: measure } : {})} onRow={onRow} onLinkLayout={onLinkLayout} links={links} />;
        })}
        {footer}
        {open && <View style={styles.request}><RequestCard request={open} /></View>}
        {live && <TurnLine turn={live} inStepWith={sessionId} style={styles.request} />}
        <Animated.View testID="transcript-dock-space" style={[styles.end, dockSpace]} />
      </ChatScroll></Animated.View> : <View testID="transcript-empty" style={{ paddingTop: headerInset }}>{footer}<StateView message="No messages" /></View>}
      {showJump && <Animated.View style={[styles.jump, jump]}><FrostedPill icon="down" accessibilityLabel="Jump to latest" onPress={() => { easing.current = true; followLatest(); }} /></Animated.View>}
    </View>
  </ChatScrollContext.Provider>;
}
/** Skips a parent's render that changes none of its props, such as a list update that changes no turn. */
export const Transcript = memo(TranscriptView);
/**
 * iOS keeps the first visible turn in place: on while the turns overflow the screen (taken so for
 * a window with earlier turns until its first content size), and in a commit that adds earlier
 * turns above; off on bottom-aligned content that fits, where a turn
 * growing below moves the turns above up and iOS would carry the offset above the top. iOS notes
 * the visible turn before a mount and corrects after it only if the mounted props still ask, so
 * "fits" and the window's start come from the content size reported after a commit, never from the
 * commit itself.
 */
const MAINTAIN = { minIndexForVisible: 0 };
const styles = StyleSheet.create({
  container: { flex: 1 },
  whole: { opacity: 1 },
  content: { flexGrow: 1, justifyContent: 'flex-end', paddingHorizontal: TRANSCRIPT_GUTTER },
  item: { paddingTop: TURN_SPACE, paddingBottom: TURN_GAP },
  packetDiscard: { alignSelf: 'flex-start', paddingTop: space.sm },
  request: { paddingBottom: TURN_GAP },
  /** A message grows out of its bubble's tail, at the row's bottom-right. */
  fromCorner: { transformOrigin: 'right bottom' },
  end: { minHeight: StyleSheet.hairlineWidth },
  jump: { position: 'absolute', alignSelf: 'center' },
});
