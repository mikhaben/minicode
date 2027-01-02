import { useCallback, useMemo, useSyncExternalStore } from 'react';
import { host, HostError, type Subscription } from '@minicode/host';
import { listSessionPins } from '@minicode/core';
import type { SessionNote, SessionNotesView } from '@minicode/protocol';
import { failureText, reasonText } from '../../app/failure';
import { onMachineStatus } from '../../app/hostRuntime';
import type { MachineKey } from '../../data/machines';
import { jsonEqual } from '../../data/storeKit';


export type PinsState = { notes: readonly SessionNote[]; loaded: boolean; error?: string };
const EMPTY: PinsState = { notes: [], loaded: false };

type Feed = { machineKey: MachineKey; sessionId: string; state: PinsState; listeners: Set<() => void>; abort?: AbortController; subscription?: Subscription; stopStatus?: () => void };
const feeds = new Map<string, Feed>();
const keyOf = (machineKey: MachineKey, sessionId: string) => `${machineKey}\n${sessionId}`;

function set(feed: Feed, state: PinsState) {
  feed.state = state;
  for (const listener of [...feed.listeners]) listener();
}

function reuse(previous: readonly SessionNote[], next: SessionNote[]): readonly SessionNote[] {
  const before = new Map(previous.map(note => [note.id, note]));
  const merged = next.map(note => { const old = before.get(note.id); return old && jsonEqual(old, note) ? old : note; });
  return merged.length === previous.length && merged.every((note, index) => note === previous[index]) ? previous : merged;
}

function load(feed: Feed): Promise<readonly SessionNote[] | undefined> {
  feed.abort?.abort();
  const abort = new AbortController();
  feed.abort = abort;
  return listSessionPins(host, feed.sessionId, { env: feed.machineKey, signal: abort.signal }).then(
    notes => {
      if (abort.signal.aborted) return undefined;
      set(feed, { notes: reuse(feed.state.notes, notes), loaded: true });
      return feed.state.notes;
    },
    error => {
      if (abort.signal.aborted) return undefined;
      if (!feed.state.notes.length && error instanceof HostError && error.wire?.reason === 'unknown_method') {
        set(feed, { notes: [], loaded: true });
        return feed.state.notes;
      }
      set(feed, { ...feed.state, error: failureText(error) });
      return undefined;
    },
  ).finally(() => {
    if (feed.abort === abort) feed.abort = undefined;
  });
}

function receive(feed: Feed, view: SessionNotesView) {
  feed.abort?.abort();
  set(feed, { notes: reuse(feed.state.notes, view.notes), loaded: true });
}

function open(feed: Feed) {
  feed.subscription = host.subscribe('sessionNotes.changed', { sessionId: feed.sessionId }, {
    snapshot: view => receive(feed, view),
    event: view => receive(feed, view),
    error: error => set(feed, { ...feed.state, error: error.message }),
    end: reason => {
      if (reason === 'unsubscribed' || !feed.listeners.size) return;
      feed.subscription = undefined;
      if (reason === 'not_found') {
        if (!feed.abort || feed.abort.signal.aborted) void load(feed);
        return;
      }
      feed.abort?.abort();
      set(feed, { ...feed.state, error: `Questions unavailable: ${reasonText(reason)}` });
    },
  }, { env: feed.machineKey });
}

function subscribe(machineKey: MachineKey, sessionId: string, listener: () => void): () => void {
  const key = keyOf(machineKey, sessionId);
  let feed = feeds.get(key);
  if (!feed) {
    const created: Feed = { machineKey, sessionId, state: EMPTY, listeners: new Set() };
    open(created);
    created.stopStatus = onMachineStatus(machineKey, status => { if (status.kind === 'open' && !created.subscription) open(created); });
    feeds.set(key, created);
    feed = created;
  }
  const mine = feed;
  mine.listeners.add(listener);
  return () => {
    mine.listeners.delete(listener);
    if (mine.listeners.size > 0) return;
    mine.abort?.abort();
    mine.stopStatus?.();
    mine.subscription?.close();
    if (feeds.get(key) === mine) feeds.delete(key);
  };
}

export function usePinsFeed<T>(machineKey: MachineKey, sessionId: string, select: (state: PinsState) => T): T {
  const listen = useCallback((listener: () => void) => subscribe(machineKey, sessionId, listener), [machineKey, sessionId]);
  const read = useCallback(() => select(feeds.get(keyOf(machineKey, sessionId))?.state ?? EMPTY), [machineKey, sessionId, select]);
  return useSyncExternalStore(listen, read);
}

const NO_NOTES: readonly SessionNote[] = [];

function askedNotes(machineKey: MachineKey, joined: string) {
  const ids = joined ? joined.split('\n') : [];
  let parts: readonly (readonly SessionNote[])[] = [];
  let notes = NO_NOTES;
  return {
    listen: (listener: () => void) => {
      const stops = ids.map(id => subscribe(machineKey, id, listener));
      return () => { for (const stop of stops) stop(); };
    },
    read: () => {
      const next = ids.map(id => feeds.get(keyOf(machineKey, id))?.state.notes ?? NO_NOTES);
      if (next.some((part, index) => part !== parts[index])) {
        parts = next;
        notes = next.flat();
      }
      return notes;
    },
  };
}

export function useAskedNotes(machineKey: MachineKey, sessionIds: readonly string[]): readonly SessionNote[] {
  const joined = sessionIds.join('\n');
  const { listen, read } = useMemo(() => askedNotes(machineKey, joined), [machineKey, joined]);
  return useSyncExternalStore(listen, read);
}

export function refreshPins(machineKey: MachineKey, sessionId: string): Promise<readonly SessionNote[] | undefined> {
  const feed = feeds.get(keyOf(machineKey, sessionId));
  if (!feed) return listSessionPins(host, sessionId, { env: machineKey }).catch(() => undefined);
  if (!feed.subscription) open(feed);
  return load(feed);
}
