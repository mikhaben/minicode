import { useEffect } from 'react';
import { SESSION_MESSAGE_SEARCH_LIMIT_NOTE } from '@minicode/core';
import { feedKey, getSessionIndex, type FeedScope, type MessageSearch, type SessionIndex } from '../../data/sessionIndex';


const NONE: ReadonlySet<string> = new Set();
const ORDER: readonly MessageSearch['status'][] = ['error', 'loading', 'waiting', 'ready', 'idle'];
let last = { hits: '', set: NONE };
/** The hit keys as one set, the same object while they are the same, so the feed's memo holds. */
function hitSet(hits: string): ReadonlySet<string> {
  if (hits !== last.hits) last = { hits, set: hits ? new Set(hits.split('\t')) : NONE };
  return last.set;
}

/**
 * Home search (D21, D43): titles filter in the indexes on every keystroke; message hits come from
 * each machine's `sessions.search` in `scope` after its index's debounce, and their sessions join
 * the list by `feedKey`. Hits join only the query they answer, so typing on never shows rows an
 * older query matched. The caller re-renders when an index's search changes (`useFeedIndexes`).
 */
export function useHomeSearch(indexes: readonly SessionIndex[], query: string, scope: FeedScope): { search: MessageSearch; include: ReadonlySet<string> } {
  const searched = scope.machine === undefined ? indexes : indexes.filter(index => index.machineKey === scope.machine);
  const machines = searched.map(index => `${index.machineKey}\t${index.serial}`).join('\n');
  useEffect(() => {
    for (const entry of machines ? machines.split('\n') : []) {
      const index = getSessionIndex(entry.slice(0, entry.indexOf('\t')));
      if (!query.trim() && index.getSearch().status === 'idle') continue;
      index.searchMessages(query, index.machineKey === scope.machine ? scope.projectId : undefined);
    }
  }, [machines, query, scope.machine, scope.projectId]);
  const searches = searched.map(index => {
    const search = index.getSearch();
    const projectId = index.machineKey === scope.machine ? scope.projectId : undefined;
    const current: MessageSearch = !query.trim() ? { query, status: 'idle', hits: [], truncated: false }
      : search.query.trim() === query.trim() && search.projectId === projectId ? search
      : { query, projectId, status: 'waiting', hits: [], truncated: false };
    return [index.machineKey, current] as const;
  });
  const status = ORDER.find(state => searches.some(([, search]) => search.status === state)) ?? 'idle';
  const answered = searches.filter(([, search]) => search.status === 'ready');
  const hits = answered.flatMap(([machine, search]) => search.hits.map(hit => feedKey(machine, hit.sessionId))).join('\t');
  const include = hitSet(hits);
  const error = searches.find(([, search]) => search.status === 'error')?.[1].error;
  const search: MessageSearch = {
    query, status, hits: searches.flatMap(([, search]) => search.hits), truncated: searches.some(([, search]) => search.truncated),
    ...(error === undefined ? {} : { error }),
  };
  return { search, include };
}

/** The line under the results: what message search is doing, or why it is not. */
export function messageSearchNote(search: MessageSearch, online: boolean): { text: string; loading?: boolean; retry?: boolean } | undefined {
  if (!online) return { text: 'Messages can’t be searched offline.' };
  if (search.status === 'loading') return { text: 'Searching messages', loading: true };
  if (search.status === 'error') return { text: search.error ?? 'Message search unavailable', retry: true };
  if (search.status === 'ready' && search.truncated) return { text: SESSION_MESSAGE_SEARCH_LIMIT_NOTE };
  return undefined;
}
