import { useCallback, useSyncExternalStore } from 'react';
import { host, type Subscription } from '@minicode/host';
import { listNotes } from '@minicode/core';
import type { Note } from '@minicode/protocol';
import { failureText, reasonText } from '../../app/failure';
import type { MachineKey } from '../../data/machines';
import { onMachineStatus } from '../../app/hostRuntime';
import { jsonEqual } from '../../data/storeKit';


/** A machine's notes (all of them, or those saved from one session); `loaded` stays true while it refreshes or fails (D53). */
export type NotesState = { notes: readonly Note[]; loaded: boolean; error?: string };
const EMPTY: NotesState = { notes: [], loaded: false };

type Feed = { machineKey: MachineKey; sessionId?: string; state: NotesState; listeners: Set<() => void>; abort?: AbortController; subscription?: Subscription; stopStatus?: () => void };
const feeds = new Map<string, Feed>();
const keyOf = (machineKey: MachineKey, sessionId?: string) => `${machineKey}\n${sessionId ?? ''}`;

function set(feed: Feed, state: NotesState) {
  feed.state = state;
  for (const listener of [...feed.listeners]) listener();
}

/** Keeps the objects of notes that did not change, so memoized rows skip a refetch that changed nothing (PC-3). */
function reuse(previous: readonly Note[], next: Note[]): readonly Note[] {
  const before = new Map(previous.map(note => [note.id, note]));
  const merged = next.map(note => { const old = before.get(note.id); return old && jsonEqual(old, note) ? old : note; });
  return merged.length === previous.length && merged.every((note, index) => note === previous[index]) ? previous : merged;
}

function load(feed: Feed): Promise<void> {
  feed.abort?.abort();
  const abort = new AbortController();
  feed.abort = abort;
  const options = { env: feed.machineKey, signal: abort.signal, ...(feed.sessionId === undefined ? {} : { sourceSessionId: feed.sessionId }) };
  return listNotes(host, options).then(
    notes => { if (!abort.signal.aborted) set(feed, { notes: reuse(feed.state.notes, notes), loaded: true }); },
    error => { if (!abort.signal.aborted) set(feed, { ...feed.state, error: failureText(error) }); },
  );
}

/** The router's queue mode keeps the subscription across the machine's drops (root D20); a final end reopens when it is open again. */
function open(feed: Feed) {
  feed.subscription = host.subscribe('notes.revision', {}, {
    snapshot: () => { void load(feed); },
    event: () => { void load(feed); },
    error: error => set(feed, { ...feed.state, error: error.message }),
    end: reason => {
      if (reason === 'unsubscribed') return;
      feed.subscription = undefined;
      feed.abort?.abort();
      set(feed, { ...feed.state, error: `Notes unavailable: ${reasonText(reason)}` });
    },
  }, { env: feed.machineKey });
}

/**
 * One `notes.revision` subscription per machine and filter, shared by every screen showing them
 * (a write from any client refetches, and so does the snapshot after a reconnect, D29). It opens
 * with the first listener and closes with the last.
 */
function subscribe(machineKey: MachineKey, sessionId: string | undefined, listener: () => void): () => void {
  const key = keyOf(machineKey, sessionId);
  let feed = feeds.get(key);
  if (!feed) {
    const created: Feed = { machineKey, ...(sessionId === undefined ? {} : { sessionId }), state: EMPTY, listeners: new Set() };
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

/** The notes of `machineKey` (or those saved from `sessionId`'s messages) and whether they are loaded. */
export function useNotesFeed(machineKey: MachineKey, sessionId?: string): NotesState {
  const listen = useCallback((listener: () => void) => subscribe(machineKey, sessionId, listener), [machineKey, sessionId]);
  const read = useCallback(() => feeds.get(keyOf(machineKey, sessionId))?.state ?? EMPTY, [machineKey, sessionId]);
  return useSyncExternalStore(listen, read);
}

/** Fetches again every open list of this machine, resolving once they answered; for Retry and right after a write. */
export function refreshNotes(machineKey: MachineKey): Promise<void> {
  return Promise.all([...feeds.values()].filter(feed => feed.machineKey === machineKey).map(feed => {
    if (!feed.subscription) open(feed);
    return load(feed);
  })).then(() => undefined);
}
