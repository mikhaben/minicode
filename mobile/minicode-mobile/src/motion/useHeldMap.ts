import { useEffect, useState, useSyncExternalStore } from 'react';
import { HeldTicker } from '@minicode/core';
import { chained } from '../data/storeKit';


function sameValues<Value>(a: ReadonlyMap<string, Value>, b: ReadonlyMap<string, Value>): boolean {
  return a === b || a.size === b.size && [...a].every(([key, value]) => b.get(key) === value);
}

/** Holds placement values, not live rows; callers own ordering and the immediate-update policy. */
export function useHeldMap<Value>(live: ReadonlyMap<string, Value>, paused: boolean, immediate = false): ReadonlyMap<string, Value> {
  const [ticker] = useState(() => new HeldTicker(live, sameValues<Value>, () => true));
  const held = useSyncExternalStore(ticker.subscribe, ticker.read).current;
  const [liveOf] = useState(() => chained((next: ReadonlyMap<string, Value>, previous: ReadonlyMap<string, Value> | undefined) =>
    previous && sameValues(previous, next) ? previous : next));
  const stableLive = liveOf(live);
  useEffect(() => {
    if (paused) ticker.stop();
    else ticker.push(stableLive, immediate || held.size === 0);
  }, [ticker, stableLive, immediate, paused, held.size]);
  useEffect(() => () => ticker.stop(), [ticker]);
  return held;
}
