import { useState } from 'react';

const NONE: ReadonlySet<string> = new Set();

/** Only appends to a visible, already-loaded thread enter; prepended history and fresh snapshots do not. */
export function useArrivingTurns(scope: string, turns: readonly { id: string }[], ready: boolean, visible: boolean) {
  const [before, setBefore] = useState(() => ({ scope, turns, ready, visible, arriving: NONE }));
  const changed = before.scope !== scope || before.turns !== turns || before.ready !== ready || before.visible !== visible;
  let arriving = before.arriving;
  if (changed) {
    const added = new Set<string>();
    if (ready && visible && before.ready && before.visible && before.scope === scope) {
      const last = before.turns.at(-1)?.id;
      const tail = last === undefined ? -1 : turns.findLastIndex(turn => turn.id === last);
      if ((last === undefined || tail >= 0) && tail + 1 < turns.length) {
        const ids = new Set(before.turns.map(turn => turn.id));
        for (const turn of turns.slice(tail + 1)) if (!ids.has(turn.id)) added.add(turn.id);
      }
    }
    arriving = added.size ? added : NONE;
    setBefore({ scope, turns, ready, visible, arriving });
  }
  return arriving;
}
