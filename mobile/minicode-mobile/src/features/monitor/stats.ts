import { useCallback, useSyncExternalStore } from 'react';
import { host, type Subscription } from '@minicode/host';
import { reduceMonitor, type MonitorState } from '@minicode/core';
import { machineStatus, onMachineStatus } from '../../app/hostRuntime';
import type { MachineKey } from '../../data/machines';

const READING: MonitorState = { kind: 'reading' };
type Feed = {
  machineKey: MachineKey; state: MonitorState; listeners: Set<() => void>;
  open: boolean; ended: boolean; generation: number;
  subscription?: Subscription; stopStatus?: () => void;
};
const feeds = new Map<MachineKey, Feed>();
function set(feed: Feed, state: MonitorState) {
  feed.state = state;
  for (const listener of [...feed.listeners]) listener();
}
function update(feed: Feed, input: Parameters<typeof reduceMonitor>[1]) {
  if (!feed.open) set(feed, reduceMonitor(feed.state, { routeOpen: false }));
  else if (!('stats' in input && input.stats === null && feed.state.kind === 'offline')) set(feed, reduceMonitor(feed.state, input));
}
function open(feed: Feed) {
  const generation = ++feed.generation;
  feed.ended = false;
  const receive = (input: Parameters<typeof reduceMonitor>[1]) => { if (feed.generation === generation) update(feed, input); };
  feed.subscription = host.subscribe('monitor.stats', {}, {
    snapshot: stats => receive({ stats }), event: stats => receive({ stats }),
    error: error => receive({ error }),
    end: end => {
      if (feed.generation !== generation) return;
      feed.ended = end !== 'environment_offline';
      receive({ end });
    },
  }, { env: feed.machineKey });
}
function close(feed: Feed) {
  feed.generation++;
  feed.subscription?.close();
  feed.subscription = undefined;
}
/**
 * One `monitor.stats` subscription per machine, shared by every screen showing it. It reads as
 * offline while the machine's connection isn't open, and a feed that ended opens again when it is.
 */
function subscribe(machineKey: MachineKey, listener: () => void): () => void {
  let feed = feeds.get(machineKey);
  if (!feed) {
    const created: Feed = { machineKey, state: READING, listeners: new Set(), open: machineStatus(machineKey).kind === 'open', ended: false, generation: 0 };
    feeds.set(machineKey, created);
    created.stopStatus = onMachineStatus(machineKey, status => {
      const wasOpen = created.open;
      created.open = status.kind === 'open';
      if (!created.open) update(created, { routeOpen: false });
      else if (!wasOpen && created.ended) { close(created); set(created, READING); open(created); }
    });
    open(created);
    if (!created.open) update(created, { routeOpen: false });
    feed = created;
  }
  const held = feed;
  held.listeners.add(listener);
  return () => {
    held.listeners.delete(listener);
    if (held.listeners.size) return;
    held.stopStatus?.(); close(held);
    if (feeds.get(machineKey) === held) feeds.delete(machineKey);
  };
}
export function useMachineStats(machineKey: MachineKey): { state: MonitorState; retry(): void } {
  const listen = useCallback((listener: () => void) => subscribe(machineKey, listener), [machineKey]);
  const read = useCallback(() => feeds.get(machineKey)?.state ?? READING, [machineKey]);
  const state = useSyncExternalStore(listen, read);
  const retry = useCallback(() => {
    const feed = feeds.get(machineKey);
    if (!feed) return;
    close(feed); set(feed, READING); open(feed);
    if (!feed.open) update(feed, { routeOpen: false });
  }, [machineKey]);
  return { state, retry };
}
