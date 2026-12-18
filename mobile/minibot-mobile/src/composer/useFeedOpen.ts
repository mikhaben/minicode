import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { useWindowDimensions } from "react-native";

export const FEED_PAGE = 8;
/** Content this many screens tall leaves room to scroll before the next page is needed; Minicode's transcript uses the same. */
const FILL_SCREENS = 2;
const AHEAD_SCREENS = 2;
const FIRST_RENDER_MIN = 20;
/** Three times Minicode's 200 ms open fade, its own deadline (Transcript.tsx FADE_DEADLINE_MS): a feed never stays hidden. */
const DEADLINE_MS = 600;
const GLYPHS_PER_LINE = 40, BODY_LINE_HEIGHT = 22, TURN_CHROME = 60;
const PIXEL_ROUNDING_SLACK = 1;
type Sized = { copyText: string };
const guessedTurnHeight = (turn: Sized) => TURN_CHROME + Math.ceil(turn.copyText.length / GLYPHS_PER_LINE) * BODY_LINE_HEIGHT;
export function latestTurnsFilling(turns: readonly Sized[], height: number): number {
  let filled = 0, count = 0;
  for (let index = turns.length - 1; index >= 0 && filled < height; index--) { filled += guessedTurnHeight(turns[index]!); count++; }
  return Math.max(1, count);
}
function turnsFillingFrom(turns: readonly Sized[], from: number, height: number): number {
  let filled = 0, count = 0;
  for (let index = from; index < turns.length && filled < height; index++) { filled += guessedTurnHeight(turns[index]!); count++; }
  return Math.max(1, count);
}
const whenIdle: (run: () => void) => unknown = (globalThis as { requestIdleCallback?: (run: () => void) => number }).requestIdleCallback ?? (run => setTimeout(run, 0));

export function useFeedOpen(turns: readonly Sized[], ready: boolean) {
  const { height: screen } = useWindowDimensions();
  const count = turns.length;
  const [start, setStart] = useState<number>();
  const [placed, setPlaced] = useState(false);
  const [openedWith, setOpenedWith] = useState<number>();
  const [revealed, setRevealed] = useState<number>();
  const viewport = useRef(0), height = useRef(0), offset = useRef(0), anchor = useRef<number | null | undefined>(undefined);
  // The list asks again on the new turns' content size, before their scroll adjustment reports it has left the top; a second page in that gap goes uncompensated.
  const grownFrom = useRef<number>(undefined);
  const toppingUp = useRef(false), alive = useRef(true);
  if (start === undefined && count > 0) setStart(count - latestTurnsFilling(turns, screen));
  // A chat known to be empty has nothing to place, and its first message mustn't hide it.
  if (ready && count === 0 && !placed) setPlaced(true);
  const first = Math.min(start ?? 0, count);
  const opening = Math.max(1, revealed === undefined || revealed < first ? count - first : Math.min(count - first, revealed - first + turnsFillingFrom(turns, revealed, screen)));
  if (placed && openedWith === undefined) setOpenedWith(opening);
  const latest = useRef({ turns, first });
  useLayoutEffect(() => { latest.current = { turns, first }; });
  useEffect(() => { alive.current = true; return () => { alive.current = false; }; }, []);
  useEffect(() => {
    if (!ready || placed) return;
    const deadline = setTimeout(() => setPlaced(true), DEADLINE_MS);
    return () => clearTimeout(deadline);
  }, [ready, placed]);
  /** Brings turn `index` into the window, with a page above it so earlier turns join out of sight. */
  const reveal = useCallback((index: number) => { setRevealed(index); setStart(current => Math.min(current ?? index, Math.max(0, index - FEED_PAGE))); }, []);
  const growByOneScreen = useCallback(() => {
    const emptyRoom = Math.max(viewport.current - height.current, 0) || viewport.current;
    setStart(current => current && Math.max(0, current - latestTurnsFilling(latest.current.turns.slice(0, current), emptyRoom)));
  }, []);
  const shorterThan = useCallback((screens: number) => latest.current.first > 0 && viewport.current > 0 && height.current < screens * viewport.current, []);
  const topUp = useCallback(() => {
    if (toppingUp.current || !shorterThan(FILL_SCREENS)) return;
    toppingUp.current = true;
    whenIdle(() => {
      toppingUp.current = false;
      if (alive.current && shorterThan(FILL_SCREENS)) growByOneScreen();
    });
  }, [shorterThan, growByOneScreen]);
  useEffect(() => { if (placed) topUp(); }, [placed, topUp]);
  function placementHolds() {
    const requested = anchor.current;
    if (requested === null) return false;
    const end = Math.max(0, height.current - viewport.current);
    if (requested === undefined) return end - offset.current <= PIXEL_ROUNDING_SLACK;
    const reachable = Math.min(Math.max(requested, 0), end);
    return Math.abs(offset.current - reachable) <= PIXEL_ROUNDING_SLACK || Math.abs(offset.current - requested) <= PIXEL_ROUNDING_SLACK;
  }
  function measure() {
    if (viewport.current <= 0 || height.current <= 0) return;
    if (placed) topUp();
    else if (shorterThan(1)) growByOneScreen();
    else if (placementHolds()) setPlaced(true);
  }
  return {
    first, placed, reveal,
    initialCount: Math.max(FIRST_RENDER_MIN, openedWith ?? opening),
    onViewport(value: number) { viewport.current = value; measure(); },
    onContentHeight(value: number) { height.current = value; measure(); },
    anchorAt(requested: number | null | undefined) { anchor.current = requested; if (!placed) measure(); },
    /** The adjustment has landed once the offset holds most of the added height; half leaves room for the reader's own move. */
    onOffset(value: number) {
      const rising = value < offset.current;
      offset.current = value;
      if (!placed) { measure(); return; }
      const added = height.current - (grownFrom.current ?? height.current);
      if (added > 0 && value >= added / 2) grownFrom.current = undefined;
      if (!rising || grownFrom.current !== undefined || latest.current.first <= 0 || value > AHEAD_SCREENS * viewport.current) return;
      grownFrom.current = height.current;
      setStart(current => current && Math.max(0, current - FEED_PAGE));
    },
  };
}
