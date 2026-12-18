import type { SessionSearchHit, SessionSearchResult } from "@minicode/protocol";

/** The existing server-search debounce (desktop usePaletteSearch, perf.md P4). */
export const SESSION_SEARCH_DEBOUNCE_MS = 200;

/** Backend crates/core/sessions/src/history.rs SEARCH_HITS / SEARCH_MESSAGE_HITS (389fe227). */
export const SESSION_MESSAGE_SEARCH_LIMIT_NOTE = "Server search limits: 80 total / 40 message hits per word and machine. Local title matches are not limited.";

export function normalizeSessionSearch(text: string): string {
  return text.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase().trim().replace(/\s+/g, " ");
}

export type SessionSearchTitle = { title: string; words: readonly string[] };
export type SessionSearchIndex<T> = ReadonlyMap<T, SessionSearchTitle>;

export function createSessionSearchIndex<T>(rows: readonly T[], titleOf: (row: T) => string): SessionSearchIndex<T> {
  return new Map(rows.map(row => {
    const title = normalizeSessionSearch(titleOf(row));
    return [row, { title, words: title.split(/[^\p{L}\p{N}_]+/u).filter(Boolean) }];
  }));
}

/** Stable rank buckets preserve the caller's view order, with no result cap or comparison sort. */
export function rankSessionSearch<T>(rows: readonly T[], index: SessionSearchIndex<T>, query: string, messageMatch: (row: T) => boolean = () => false): T[] {
  const needle = normalizeSessionSearch(query);
  if (!needle) return [...rows];
  const words = needle.split(" ");
  const exact: T[] = [], prefix: T[] = [], wordPrefix: T[] = [], substring: T[] = [], messages: T[] = [];
  for (const row of rows) {
    const title = index.get(row);
    if (title?.title === needle) exact.push(row);
    else if (title?.title.startsWith(needle)) prefix.push(row);
    else if (title && words.every(word => title.words.some(part => part.startsWith(word)))) wordPrefix.push(row);
    else if (title?.title.includes(needle)) substring.push(row);
    else if (messageMatch(row)) messages.push(row);
  }
  return [...exact, ...prefix, ...wordPrefix, ...substring, ...messages];
}

/** Each word may occur in the title or any message, not necessarily in one contiguous phrase. */
export async function searchSessionMessageMatches(
  query: string,
  search: (word: string) => Promise<SessionSearchResult>,
): Promise<SessionSearchResult> {
  const terms = new Map(query.trim().split(/\s+/).filter(Boolean).map(word => [normalizeSessionSearch(word), word]));
  if (!terms.size) return { hits: [], truncated: false };
  const results = await Promise.all([...terms].map(async ([word, raw]) => ({ word, result: await search(raw) })));
  const candidates = new Map<string, { hit: SessionSearchHit; words: Set<string>; title: string }>();
  for (const { word, result } of results) for (const hit of result.hits ?? []) {
    if (hit.kind !== "message") continue;
    const candidate = candidates.get(hit.sessionId) ?? { hit, words: new Set<string>(), title: normalizeSessionSearch(hit.title) };
    candidate.words.add(word);
    candidates.set(hit.sessionId, candidate);
  }
  return {
    hits: [...candidates.values()].filter(candidate => [...terms.keys()].every(word => candidate.words.has(word) || candidate.title.includes(word))).map(candidate => candidate.hit),
    truncated: results.some(({ result }) => result.truncated),
  };
}
