import { useState } from 'react';
import { holdWorkingPlaces, orderSessionsByActivity, sessionActivityAt, SESSION_STATUS_PRIORITY, type SessionRowStatus, type WorkingKeys } from '@minicode/core';
import { feedItems } from '../../data/homeFeed';
import { homeRowStatus, placeStatus, type FeedScope, type HomeItem, type HomeOrder, type HomeRow, type HomeView, type SessionIndex } from '../../data/sessionIndex';
import { chained } from '../../data/storeKit';
import { sendWorking } from '../../chat/sendWorking';
import { useHeldMap } from '../../motion/useHeldMap';


type Statuses = ReadonlyMap<string, SessionRowStatus>;
type OrderEntry = { id: string; status: SessionRowStatus };
type CachedOrder = { entries: readonly OrderEntry[]; order: HomeOrder };
type CachedSending = { items: readonly HomeItem[]; sendingKeys: readonly string[]; result: readonly HomeItem[] };
const NO_SENDS: ReadonlyMap<string, number> = new Map();

function sameWorkingKeys(a: WorkingKeys, b: WorkingKeys): boolean {
  if (a === b) return true;
  if (a.size !== b.size) return false;
  for (const [key, value] of a) if (b.get(key) !== value) return false;
  return true;
}

function sameOrderEntries(a: readonly OrderEntry[], b: readonly OrderEntry[]): boolean {
  if (a.length !== b.length) return false;
  for (let index = 0; index < a.length; index++) {
    if (a[index]!.id !== b[index]!.id || a[index]!.status !== b[index]!.status) return false;
  }
  return true;
}

function sameStrings(a: readonly string[], b: readonly string[]): boolean {
  if (a.length !== b.length) return false;
  for (let index = 0; index < a.length; index++) if (a[index] !== b[index]) return false;
  return true;
}

type Placement = { id: string; pinned: boolean | undefined; activityAt: number; userInputAt: number | null | undefined };
type Placements = { lists: readonly (readonly HomeRow[])[]; sending: ReadonlyMap<string, number>; rows: readonly Placement[]; live: Statuses };

function placements(lists: readonly (readonly HomeRow[])[], sending: ReadonlyMap<string, number>, previous: Placements | undefined): Placements {
  if (previous && previous.sending === sending && previous.lists.length === lists.length && previous.lists.every((list, index) => list === lists[index])) return previous;
  const rows: Placement[] = [], live = new Map<string, SessionRowStatus>();
  for (const list of lists) for (const row of list) {
    const { key, session } = row, own = homeRowStatus(row);
    rows.push({ id: key, pinned: session.pinned, activityAt: sessionActivityAt(session), userInputAt: session.latestTurn?.lastUserInputAt });
    live.set(key, own !== 'needs' && own !== 'working' && sendWorking(sending, row.machine, session.id, session.revision) ? 'sending' : placeStatus(row));
  }
  return { lists, sending, rows, live };
}

type OrderingInput = { rows: readonly Placement[]; live: Statuses; held: Statuses; keys: WorkingKeys; atPress: WorkingKeys | undefined };
type Ordering = { input: OrderingInput; placed: ReturnType<typeof holdWorkingPlaces<Placement>>; entries: readonly OrderEntry[] };

function ordering(input: OrderingInput, previous: Ordering | undefined): Ordering {
  const { rows, live, held, keys, atPress } = input, last = previous?.input;
  if (previous && last && last.rows === rows && last.live === live && last.held === held && last.keys === keys && last.atPress === atPress) return previous;
  const status = (id: string) => held.get(id) ?? live.get(id)!;
  const priority = (row: Placement) => SESSION_STATUS_PRIORITY[status(row.id)];
  const placed = holdWorkingPlaces(rows, priority, keys);
  const ordered = orderSessionsByActivity(atPress ? placed.sessions.map(row => {
    const rank = atPress.get(row.id);
    return rank === undefined || !placed.keys.has(row.id) ? row : { ...row, activityAt: rank };
  }) : placed.sessions, priority);
  return { input, placed, entries: ordered.map(row => ({ id: row.id, status: status(row.id) })) };
}

/**
 * Hold only placement, across every machine before search/scope/collapse, never the rows themselves.
 * `sending` (`useSendingSessions`) makes a session this phone is sending a message read as sending
 * from the tap, before the machine's own `sending` says so (plan D6).
 */
export function useHomeItems(indexes: readonly SessionIndex[], view: HomeView, collapsed: ReadonlySet<string>, query: string, scope: FeedScope, include: ReadonlySet<string>, paused = false, sending = NO_SENDS, groupAcrossMachines = true) {
  const [placementsOf] = useState(() => chained(placements));
  const { rows, live } = placementsOf(indexes.map(index => index.getRowItems(false)), sending);
  // Reduced Motion disables animation, not the hold that protects a row's touch target.
  const held = useHeldMap(live, paused);
  const [working, setWorking] = useState<{ keys: WorkingKeys; atPress?: WorkingKeys }>(() => ({ keys: new Map() }));
  const atPress = paused ? working.atPress ?? working.keys : undefined;
  const [orderingOf] = useState(() => chained(ordering));
  const { placed, entries } = orderingOf({ rows, live, held, keys: working.keys, atPress });
  if (atPress !== working.atPress || !sameWorkingKeys(placed.keys, working.keys)) {
    setWorking({ keys: placed.keys, atPress });
  }
  const [orderOf] = useState(() => chained((entries: readonly OrderEntry[], previous: CachedOrder | undefined): CachedOrder => {
    if (previous && sameOrderEntries(previous.entries, entries)) return previous;
    const byKey = new Map(entries.map((entry, index) => [entry.id, { status: entry.status, index }]));
    return {
      entries,
      order: {
        status: row => byKey.get(row.key)?.status ?? placeStatus(row),
        compare: (a, b) => byKey.get(a.key)!.index - byKey.get(b.key)!.index,
      },
    };
  }));
  const order = orderOf(entries).order;
  const items = feedItems(indexes, view, collapsed, query, scope, include, order, groupAcrossMachines);
  const sendingKeys = items.filter(item => item.kind === 'row' && live.get(item.key) === 'sending' && homeRowStatus(item) !== 'sending').map(item => item.key);
  const [sendingItemsOf] = useState(() => chained((list: readonly HomeItem[], keys: readonly string[], previous: CachedSending | undefined): CachedSending => {
    if (previous && previous.items === list && sameStrings(previous.sendingKeys, keys)) return previous;
    if (keys.length === 0) return { items: list, sendingKeys: keys, result: list };
    const set = new Set(keys);
    return {
      items: list,
      sendingKeys: keys,
      result: list.map(item => item.kind === 'row' && set.has(item.key) ? { ...item, status: 'sending' as const } : item),
    };
  }));
  return sendingItemsOf(items, sendingKeys).result;
}
