import { useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from 'react';
import { HeldTicker } from '@minicode/core';


function sameValues<Value>(a: ReadonlyMap<string, Value>, b: ReadonlyMap<string, Value>): boolean {
  return a.size === b.size && [...a].every(([key, value]) => b.get(key) === value);
}

/** Holds placement values, not live rows; callers own ordering and the immediate-update policy. */
export function useHeldMap<Value>(live: ReadonlyMap<string, Value>, paused: boolean, immediate = false): ReadonlyMap<string, Value> {
  const [ticker] = useState(() => new HeldTicker(live, sameValues<Value>, () => true));
  const held = useSyncExternalStore(ticker.subscribe, ticker.read).current;
  const key = JSON.stringify([...live]);
  const latest = useRef(live);
  useLayoutEffect(() => { latest.current = live; });
  useEffect(() => {
    if (paused) ticker.stop();
    else ticker.push(latest.current, immediate || held.size === 0);
  }, [ticker, key, immediate, paused, held.size]);
  useEffect(() => () => ticker.stop(), [ticker]);
  return held;
}
