import { useMemo, useState } from 'react';
import { holdWorkingPlaces, orderSessionsByActivity, sessionActivityAt, SESSION_STATUS_PRIORITY, type SessionRowStatus, type WorkingKeys } from '@minicode/core';
import { feedItems } from '../../data/homeFeed';
import { homeRowStatus, placeStatus, type FeedScope, type HomeOrder, type HomeRow, type HomeView, type SessionIndex } from '../../data/sessionIndex';
import { sendWorking } from '../../chat/sendWorking';
import { useHeldMap } from '../../motion/useHeldMap';


type Statuses = ReadonlyMap<string, SessionRowStatus>;
const NO_SENDS: ReadonlyMap<string, number> = new Map();

/**
 * Hold only placement, across every machine before search/scope/collapse, never the rows themselves.
 * `sending` (`useSendingSessions`) makes a session this phone is sending a message read as sending
 * from the tap, before the machine's own `sending` says so (plan D6).
 */
export function useHomeItems(indexes: readonly SessionIndex[], view: HomeView, collapsed: ReadonlySet<string>, query: string, scope: FeedScope, include: ReadonlySet<string>, paused = false, sending = NO_SENDS, groupAcrossMachines = true) {
  const rows = indexes.flatMap(index => index.getRowItems(false)).map(row => ({
    id: row.key, pinned: row.session.pinned, activityAt: sessionActivityAt(row.session),
    userInputAt: row.session.latestTurn?.lastUserInputAt, row,
  }));
  const statusOf = (row: HomeRow): SessionRowStatus => {
    const own = homeRowStatus(row);
    return own !== 'needs' && own !== 'working' && sendWorking(sending, row.machine, row.session.id, row.session.revision) ? 'sending' : placeStatus(row);
  };
  const live: Statuses = new Map(rows.map(({ row }) => [row.key, statusOf(row)]));
  // Reduced Motion disables animation, not the hold that protects a row's touch target.
  const held = useHeldMap(live, paused);
  const status = (id: string) => held.get(id) ?? live.get(id)!;
  const priority = (row: (typeof rows)[number]) => SESSION_STATUS_PRIORITY[status(row.id)];
  const [working, setWorking] = useState<{ keys: WorkingKeys; atPress?: WorkingKeys }>(() => ({ keys: new Map() }));
  const atPress = paused ? working.atPress ?? working.keys : undefined;
  const placed = holdWorkingPlaces(rows, priority, working.keys);
  if (atPress !== working.atPress || JSON.stringify([...placed.keys]) !== JSON.stringify([...working.keys])) {
    setWorking({ keys: placed.keys, atPress });
  }
  const ordered = orderSessionsByActivity(atPress ? placed.sessions.map(row => {
    const rank = atPress.get(row.id);
    return rank === undefined || !placed.keys.has(row.id) ? row : { ...row, activityAt: rank };
  }) : placed.sessions, priority);
  const positions = JSON.stringify(ordered.map(row => [row.id, status(row.id)]));
  const order = useMemo<HomeOrder>(() => {
    const placed: [string, SessionRowStatus][] = JSON.parse(positions);
    const byKey = new Map(placed.map(([id, status], index) => [id, { status, index }]));
    return {
      status: row => byKey.get(row.key)?.status ?? placeStatus(row),
      compare: (a, b) => byKey.get(a.key)!.index - byKey.get(b.key)!.index,
    };
  }, [positions]);
  const items = feedItems(indexes, view, collapsed, query, scope, include, order, groupAcrossMachines);
  const sendingRows = JSON.stringify(items.filter(item => item.kind === 'row' && live.get(item.key) === 'sending' && homeRowStatus(item) !== 'sending').map(item => item.key));
  return useMemo(() => {
    const keys = new Set<string>(JSON.parse(sendingRows));
    return items.map(item => item.kind === 'row' && keys.has(item.key) ? { ...item, status: 'sending' as const } : item);
  }, [items, sendingRows]);
}
