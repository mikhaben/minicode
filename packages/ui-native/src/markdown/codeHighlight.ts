import { Lru } from './lru';

/** Keyword, string, number, comment, function call, type name: the mockup's `hl-*` classes. */
export type HighlightKind = 'k' | 's' | 'n' | 'c' | 'f' | 't';
export type HighlightRun = { text: string; kind?: HighlightKind };
export type HighlightedLine = readonly HighlightRun[];

/** Policy (PC-18): highlighted blocks kept, keyed by language and code. */
export const HIGHLIGHT_CACHE_ENTRIES = 256;

const KEYWORDS = new Set('fn let mut pub use struct enum impl match if else for while loop return async await const static mod crate self Self where trait type as in break continue move ref true false None Some Ok Err function var export import from default class extends new this interface def lambda yield with try except finally raise pass and or not is elif package func defer select case switch null undefined'.split(' '));
const HASH_COMMENTS = /^(py|python|sh|bash|zsh|toml|yaml|yml)$/;
const HASH = /(#.*$)|("(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*')|(\b\d[\d_.]*\b)|([A-Za-z_]\w*)/gm;
const SLASH = /(\/\/.*$)|("(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|`(?:\\.|[^`\\])*`)|(\b\d[\d_.]*\b)|([A-Za-z_]\w*)/gm;

/** The mockup's `hl()` for one line: comments, strings, numbers, keywords, calls and type names. */
function highlightLine(line: string, lang: string): HighlightRun[] {
  const pattern = new RegExp(HASH_COMMENTS.test(lang) ? HASH : SLASH);
  const runs: HighlightRun[] = [];
  let last = 0;
  const plain = (text: string) => {
    if (!text) return;
    const previous = runs[runs.length - 1];
    if (previous && !previous.kind) previous.text += text;
    else runs.push({ text });
  };
  for (let match = pattern.exec(line); match; match = pattern.exec(line)) {
    const [text, comment, string, number, identifier] = match;
    plain(line.slice(last, match.index));
    last = match.index + text.length;
    let kind: HighlightKind | undefined;
    if (comment) kind = 'c';
    else if (string) kind = 's';
    else if (number) kind = 'n';
    else if (identifier) {
      const next = line[last];
      if (KEYWORDS.has(identifier)) kind = 'k';
      else if (next === '(' || next === '!') kind = 'f';
      else if (/^[A-Z]/.test(identifier)) kind = 't';
    }
    if (kind) runs.push({ text, kind });
    else plain(text);
  }
  plain(line.slice(last));
  return runs;
}

const cache = new Lru<string, readonly HighlightedLine[]>(HIGHLIGHT_CACHE_ENTRIES);

/**
 * Runs per line for nested `Text` (D45): no view per token. Call it only for a closed fence; the
 * result is cached, so the same block highlights once.
 */
export function highlightCode(code: string, lang: string): readonly HighlightedLine[] {
  const language = lang.trim().split(/\s+/)[0]?.toLowerCase() ?? '';
  const key = `${language}\0${code}`;
  const known = cache.get(key);
  if (known) return known;
  const lines = code.replace(/\n$/, '').split('\n').map(line => highlightLine(line, language));
  cache.set(key, lines);
  return lines;
}
