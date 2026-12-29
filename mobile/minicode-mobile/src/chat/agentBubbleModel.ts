import type { LayoutRectangle } from 'react-native';
import { isSessionBusy, nativeAgentStatus, type BuiltinRun, type SessionRow } from '@minicode/core';
import type { BubbleAnchor } from '../data/prefs';
import { size, space } from '../theme/type';


/** One agent the pill counts: an agent the session started, or one of its harness's own runs. */
export type BubbleAgent = Pick<SessionRow, 'id' | 'status' | 'needsInput' | 'updatedAt' | 'createdAt'> & Partial<Pick<SessionRow, 'backgroundTasks' | 'backgroundAgents' | 'sending'>>;

/**
 * The pill's crew: the agents the session started, then its harness's own runs, each run
 * working only while the shared rule says it runs and dated by its turn's start.
 */
export function crewOf(children: readonly BubbleAgent[], runs: readonly BuiltinRun[]): BubbleAgent[] {
  return [...children, ...runs.map((run): BubbleAgent => {
    const nativeKind = run.native ? nativeAgentStatus(run.native).kind : undefined;
    const running = nativeKind !== undefined ? nativeKind === 'running' : run.state === 'working';
    const waiting = nativeKind === 'waiting';
    return {
      id: `run:${run.id}`, status: running ? 'running' : 'idle', needsInput: waiting, createdAt: run.startedAt ?? 0, updatedAt: run.startedAt ?? 0,
    };
  })];
}

/**
 * An agent runs a turn, its own subagents run or it sends a message of the user's (backend D276),
 * and it waits on nobody. Background commands alone don't count (backend D278).
 */
export function isWorking(row: Pick<SessionRow, 'status' | 'needsInput'> & Partial<Pick<SessionRow, 'backgroundTasks' | 'backgroundAgents' | 'sending'>>): boolean {
  return isSessionBusy(row) && !row.needsInput;
}

/**
 * The agents pill's number and ink, as the desktop's Overview pill counts them: the working agents
 * while any works, else those waiting on the user, else all of them. Nothing without agents.
 */
export function agentsPill(rows: readonly BubbleAgent[]): { tone: 'working' | 'needs' | 'quiet'; count: number } | undefined {
  if (!rows.length) return undefined;
  let working = 0, waiting = 0, total = 0;
  const seen = new Set<string>();
  for (const row of rows) {
    if (seen.has(row.id)) continue;
    seen.add(row.id);
    total++;
    if (isWorking(row)) working++;
    else if (row.needsInput) waiting++;
  }
  if (working) return { tone: 'working', count: working };
  return waiting ? { tone: 'needs', count: waiting } : { tone: 'quiet', count: total };
}

/** One turn of the working pill's orbit light (`ORBIT` in the desktop's glass_pill.rs). */
export const ORBIT_MS = 2400;

/**
 * How lit the pill's border is at `turn` of a rotation, 0 to 1: dark until 55 %, full at 75 %,
 * dark again from 90 % (glass_pill.rs `orbit_light`).
 */
export function orbitLight(turn: number): number {
  'worklet';
  const at = turn - Math.floor(turn);
  if (at <= 0.55 || at >= 0.9) return 0;
  return at <= 0.75 ? (at - 0.55) / 0.2 : (0.9 - at) / 0.15;
}

/**
 * The point `at` of the way clockwise round a `width` × `height` stadium inset by `inset`, from the
 * top edge's left end (glass_pill.rs `stadium_point`).
 */
export function stadiumPoint(width: number, height: number, inset: number, at: number): { x: number; y: number } {
  const w = width - inset * 2, h = height - inset * 2;
  const radius = Math.min(h / 2, w / 2);
  const straight = Math.max(w - radius * 2, 0);
  const arc = Math.PI * radius;
  const along = (at - Math.floor(at)) * (straight * 2 + arc * 2);
  if (along < straight) return { x: inset + radius + along, y: inset };
  if (along < straight + arc) {
    const angle = -Math.PI / 2 + (along - straight) / radius;
    return { x: inset + radius + straight + radius * Math.cos(angle), y: inset + radius + radius * Math.sin(angle) };
  }
  if (along < straight * 2 + arc) return { x: inset + radius + straight - (along - straight - arc), y: inset + radius * 2 };
  const angle = Math.PI / 2 + (along - straight * 2 - arc) / radius;
  return { x: inset + radius + radius * Math.cos(angle), y: inset + radius + radius * Math.sin(angle) };
}

/**
 * The stadium's outline as `count` straight pieces, each with the turn clockwise from the top of
 * the pill's centre to its midpoint, which the orbit light reads (glass_pill.rs `paint_orbit`).
 */
export function orbitSegments(width: number, height: number, inset: number, count: number): { d: string; turn: number }[] {
  return Array.from({ length: count }, (_, index) => {
    const from = stadiumPoint(width, height, inset, index / count), to = stadiumPoint(width, height, inset, (index + 1) / count);
    const dx = (from.x + to.x) / 2 - width / 2, dy = (from.y + to.y) / 2 - height / 2;
    const angle = Math.atan2(dx, -dy);
    return { d: `M${from.x} ${from.y}L${to.x} ${to.y}`, turn: (angle < 0 ? angle + Math.PI * 2 : angle) / (Math.PI * 2) };
  });
}

/**
 * Where the bubble can rest, in screen points: its side `margin`, the top anchors' `top` edge
 * under the header, the `bottom` edge the composer anchors rest on, and the bubble's own size.
 */
export type BubbleFrame = { width: number; top: number; bottom: number; margin: number; bubbleWidth: number; bubbleHeight: number };

/** The bubble's 44 pt height: the touch target (Apple HIG), so one agent makes a circle. */
export const BUBBLE_HEIGHT = size.hit;
export const BUBBLE_GAP = space.sm;

export type ChatLines = {
  width: number; height: number; header: number; bannerClearance?: number;
  keyboardHeight: number; keyboardProgress: number; keyboardOffset: number; composerHeight: number;
};

export function dockTop(lines: ChatLines): number {
  'worklet';
  return lines.height + lines.keyboardHeight + lines.keyboardProgress * lines.keyboardOffset - lines.composerHeight;
}

export function bubbleFrame(lines: ChatLines, bubbleWidth: number): BubbleFrame {
  'worklet';
  const dock = dockTop(lines);
  return {
    width: lines.width, top: lines.header + space.sm + (lines.bannerClearance ?? 0), bottom: dock - size.fade - space.sm,
    margin: space.md, bubbleWidth, bubbleHeight: BUBBLE_HEIGHT,
  };
}

/** The bubble's top-left corner at `anchor`; a composer anchor never rises above the top ones. */
export function anchorPoint(anchor: BubbleAnchor, frame: BubbleFrame): { x: number; y: number } {
  'worklet';
  const left = anchor === 'top-left' || anchor === 'bottom-left';
  const top = anchor === 'top-left' || anchor === 'top-right';
  return {
    x: left ? frame.margin : frame.width - frame.margin - frame.bubbleWidth,
    y: top ? frame.top : Math.max(frame.top, frame.bottom - frame.bubbleHeight),
  };
}

/**
 * The bubbles' block at `anchor`, moved by the drag's (`dx`, `dy`). A right corner is held as the
 * screen's edge less 100 % of the block's own width, so it needs no measurement: Reanimated 4.5
 * can drop a settled transform before copying it to React (getSettledUpdates, when the JS timers
 * miss its 1-2 s window, as in the background), and the next render then redraws React's copy,
 * which has to be right at whatever width the block has grown to.
 */
export function blockTransform(anchor: BubbleAnchor, frame: BubbleFrame, dx: number, dy: number) {
  'worklet';
  const left = anchor === 'top-left' || anchor === 'bottom-left';
  return [
    { translateX: (left ? frame.margin : frame.width - frame.margin) + dx },
    { translateX: left ? '0%' as const : '-100%' as const },
    { translateY: anchorPoint(anchor, frame).y + dy },
  ];
}

/** The anchor nearest the bubble's top-left corner at (`x`, `y`): where a drag lets go of it. */
export function nearestAnchor(x: number, y: number, frame: BubbleFrame): BubbleAnchor {
  'worklet';
  const anchors: BubbleAnchor[] = ['top-left', 'top-right', 'bottom-left', 'bottom-right'];
  let best: BubbleAnchor = 'top-left', distance = Infinity;
  for (const anchor of anchors) {
    const point = anchorPoint(anchor, frame);
    const next = (point.x - x) ** 2 + (point.y - y) ** 2;
    if (next < distance) { best = anchor; distance = next; }
  }
  return best;
}

export function bubbleRowOverDock(anchor: BubbleAnchor, lines: ChatLines, blockWidth: number): LayoutRectangle {
  'worklet';
  const frame = bubbleFrame(lines, blockWidth), at = anchorPoint(anchor, frame);
  return { x: at.x, y: at.y - dockTop(lines), width: blockWidth, height: frame.bubbleHeight };
}

export function clearBesideBubbles(clear: LayoutRectangle, row: LayoutRectangle | null): { x: number; y: number } {
  'worklet';
  if (!row || clear.x >= row.x + row.width || row.x >= clear.x + clear.width || clear.y >= row.y + row.height || row.y >= clear.y + clear.height) return { x: 0, y: 0 };
  return { x: row.x - BUBBLE_GAP - (clear.x + clear.width), y: row.y + (row.height - clear.height) / 2 - clear.y };
}
