import MarkdownIt from 'markdown-it';
import type StateCore from 'markdown-it/lib/rules_core/state_core.mjs';
import type Token from 'markdown-it/lib/token.mjs';
import { plainTextPaths, resolveWorkspaceFileReference } from '@minicode/core';
import { hashString, Lru } from './lru';
import { highlightCode, type HighlightedLine } from './codeHighlight';
import { fileRef } from './fileRef';

export type Reference = { href: string; title?: string };
/** What a block is, for the space around it. */
export type Block = 'paragraph' | 'heading' | 'list' | 'quote' | 'code' | 'table' | 'rule';
/**
 * The desktop's space above and below each block (AgentMarkdown over styles/index.css): a
 * paragraph's `margin-top: 1rem`, a list's 0.5rem, a heading's `mt-6 mb-2`, `my-4` around quotes,
 * code and tables, `my-6` around a rule. Adjacent margins collapse there, so the gap between two
 * blocks is the larger of the first's bottom and the second's top.
 */
const SPACE: Readonly<Record<Block, readonly [top: number, bottom: number]>> = {
  paragraph: [16, 0], heading: [24, 8], list: [8, 0], quote: [16, 16], code: [16, 16], table: [16, 16], rule: [24, 24],
};
/** The space above `next`; the first block of a reply or a container has none. */
export function blockGap(previous: Block | undefined, next: Block): number {
  return previous ? Math.max(SPACE[previous][1], SPACE[next][0]) : 0;
}
/** The block a top-level markdown-it token opens. */
export function blockOf(type: string): Block {
  switch (type) {
    case 'heading_open': return 'heading';
    case 'bullet_list_open': case 'ordered_list_open': return 'list';
    case 'blockquote_open': return 'quote';
    case 'fence': case 'code_block': return 'code';
    case 'table_open': return 'table';
    case 'hr': return 'rule';
    default: return 'paragraph';
  }
}
/**
 * One top-level block of a reply (D44). `key` is the segment's source, a hash of the reference
 * definitions it uses and its settled flag (D70): a memoized segment re-renders only when one of
 * those changes. A code segment carries its fence's language and code.
 */
export type MarkdownSegment = {
  id: string;
  key: string;
  kind: 'markdown' | 'code';
  block: Block;
  source: string;
  /** No more text can change it: a closed fence, a block followed by another, or a finished reply. */
  settled: boolean;
  references?: Readonly<Record<string, Reference>>;
  lang?: string;
  code?: string;
};
/** Policy (PC-18): parsed segments kept, keyed by segment key. */
export const SEGMENT_CACHE_ENTRIES = 256;

/**
 * Bare URLs link only with a scheme: linkify-it's fuzzy links, which include `www.` hosts, would
 * turn file names such as `notes.md` or `main.rs` (country-code domains) into links.
 */
const parser = new MarkdownIt({ html: false, linkify: true });
const validateLink = parser.validateLink;
parser.validateLink = href => validateLink(href) || (href.startsWith('file://') && !!resolveWorkspaceFileReference(href));
parser.linkify.set({ fuzzyLink: false });
parser.core.ruler.before('inline', 'task_items', taskItems);
parser.core.ruler.after('text_join', 'prose_file_paths', proseFilePaths);

/** Task state belongs to the item; its first paragraph is parsed without the marker. */
function taskItems(state: StateCore) {
  for (let index = 0; index < state.tokens.length - 2; index++) {
    const item = state.tokens[index], paragraph = state.tokens[index + 1], inline = state.tokens[index + 2];
    if (item.type !== 'list_item_open' || paragraph.type !== 'paragraph_open' || inline.type !== 'inline') continue;
    const marker = /^\[([ xX])\](?:\s+|$)/.exec(inline.content);
    if (!marker) continue;
    item.attrSet('data-task-checked', String(marker[1] !== ' '));
    inline.content = inline.content.slice(marker[0].length);
  }
}

/** A file path in prose becomes inline code, so it shows as inline code's file pill, as on the desktop. */
function proseFilePaths(state: StateCore) {
  for (const block of state.tokens) {
    if (block.type !== 'inline' || !block.children) continue;
    let links = 0;
    block.children = block.children.flatMap(token => {
      if (token.type === 'link_open') links++;
      else if (token.type === 'link_close') links--;
      return token.type === 'text' && !links ? proseWithPaths(token, state) : [token];
    });
  }
}

function proseWithPaths(token: Token, state: StateCore): Token[] {
  const value = token.content;
  const tokens: Token[] = [];
  const piece = (type: 'text' | 'code_inline', content: string) => {
    const next = new state.Token(type, type === 'text' ? '' : 'code', 0);
    next.content = content;
    if (type === 'code_inline') next.markup = '`';
    tokens.push(next);
  };
  let at = 0;
  for (const { start, end } of plainTextPaths(value)) {
    const path = value.slice(start, end);
    if (!fileRef(path)) continue;
    if (start > at) piece('text', value.slice(at, start));
    piece('code_inline', path);
    at = end;
  }
  if (at === 0) return [token];
  if (at < value.length) piece('text', value.slice(at));
  return tokens;
}

/** The links the phone opens: web pages and mail. */
export const OPENABLE = /^(https?:|mailto:)/i;
/** `text` as plain runs and the scheme URLs in it the phone opens (`url`), by the same rule as replies. */
export function linkRuns(text: string): { text: string; url?: string }[] {
  const runs: { text: string; url?: string }[] = [];
  let at = 0;
  for (const match of parser.linkify.match(text) ?? []) {
    if (!OPENABLE.test(match.url)) continue;
    if (match.index > at) runs.push({ text: text.slice(at, match.index) });
    runs.push({ text: match.raw, url: match.url });
    at = match.lastIndex;
  }
  if (at < text.length) runs.push({ text: text.slice(at) });
  return runs;
}
/**
 * The split reads only top-level block tokens and the reference definitions, which the block pass
 * makes and the inline pass never changes, so its parse skips the inline rules; each segment's
 * own parse (`segmentTokens`) runs them.
 */
const blockParser = new MarkdownIt({ html: false, linkify: false });
blockParser.validateLink = parser.validateLink;
blockParser.core.ruler.disable(['inline', 'text_join']);
const FENCE_LINE = /^ {0,3}(`{3,}|~{3,})[ \t]*$/;

function fenceClosed(lines: readonly string[], start: number, end: number, markup: string): boolean {
  if (end - start < 2) return false;
  const close = FENCE_LINE.exec(lines[end - 1] ?? '');
  return !!close && close[1][0] === markup[0] && close[1].length >= markup.length;
}

/** The reply's reference definitions this source names, as `[label]` in markdown-it's normalized form. */
function usedReferences(source: string, references: Readonly<Record<string, Reference>>): Record<string, Reference> | undefined {
  const labels = Object.keys(references);
  if (!labels.length) return undefined;
  const normalized = source.replace(/\s+/g, ' ').toUpperCase();
  const used = labels.filter(label => normalized.includes(`[${label}]`)).sort();
  if (!used.length) return undefined;
  return Object.fromEntries(used.map(label => [label, references[label]]));
}

type Blocks = { blocks: Token[]; lines: string[]; references: Record<string, Reference> };

function blockParse(normalized: string): Blocks {
  const env: { references?: Record<string, Reference> } = {};
  const tokens = blockParser.parse(normalized, env);
  return { blocks: tokens.filter(token => token.level === 0 && token.map && token.nesting !== -1), lines: normalized.split('\n'), references: env.references ?? {} };
}

function segmentsOf({ blocks, lines, references }: Blocks, firstIndex: number, streaming: boolean, previous?: readonly MarkdownSegment[]): MarkdownSegment[] {
  return blocks.map((token, local): MarkdownSegment => {
    const index = firstIndex + local;
    const [start, end] = token.map!;
    const source = lines.slice(start, end).join('\n');
    const last = local === blocks.length - 1;
    const code = token.type === 'fence' || token.type === 'code_block';
    const settled = token.type === 'fence' ? fenceClosed(lines, start, end, token.markup) || !streaming : !last || !streaming;
    const used = code ? undefined : usedReferences(source, references);
    const key = `${settled ? 's' : 'u'}${used ? hashString(JSON.stringify(used)) : ''}:${source}`;
    const old = previous?.[index];
    if (old && old.key === key) return old;
    return {
      id: `segment:${index}`, key, kind: code ? 'code' : 'markdown', block: blockOf(token.type), source, settled,
      ...(used ? { references: used } : {}),
      ...(code ? { lang: token.info.trim().split(/\s+/)[0] ?? '', code: token.content.replace(/\n$/, '') } : {}),
    };
  });
}

function reused(segments: MarkdownSegment[], previous?: readonly MarkdownSegment[]): readonly MarkdownSegment[] {
  return previous && previous.length === segments.length && segments.every((segment, index) => segment === previous[index]) ? previous : segments;
}

/**
 * Splits a reply into top-level markdown blocks using one block parse and its token line maps. Segments
 * whose key is unchanged at the same position are the `previous` objects, and the result is
 * `previous` itself when no segment changed, so streaming re-renders only the segment it grows.
 */
export function splitReply(text: string, streaming: boolean, previous?: readonly MarkdownSegment[]): readonly MarkdownSegment[] {
  return reused(segmentsOf(blockParse(text.replace(/\r\n?/g, '\n')), 0, streaming, previous), previous);
}

const SEGMENTS_A_GROWING_END_CAN_RESHAPE = 4;
type ReplySplit = { normalized: string; segments: readonly MarkdownSegment[]; offsets: readonly number[] };

function blockOffsets({ blocks, lines }: Blocks, base: number): number[] {
  const lineOffsets = [0];
  for (const line of lines) lineOffsets.push(lineOffsets[lineOffsets.length - 1] + line.length + 1);
  return blocks.map(token => base + lineOffsets[token.map![0]]);
}

function wholeReply(normalized: string, streaming: boolean, previous?: readonly MarkdownSegment[]): ReplySplit {
  const parsed = blockParse(normalized);
  return { normalized, segments: reused(segmentsOf(parsed, 0, streaming, previous), previous), offsets: blockOffsets(parsed, 0) };
}

function growReply(previous: ReplySplit | undefined, text: string, streaming: boolean): ReplySplit {
  const normalized = text.replace(/\r\n?/g, '\n');
  if (
    !previous ||
    previous.segments.length <= SEGMENTS_A_GROWING_END_CAN_RESHAPE ||
    !normalized.startsWith(previous.normalized) ||
    normalized.includes(']:')
  )
    return wholeReply(normalized, streaming, previous?.segments);
  const settled = previous.segments.length - SEGMENTS_A_GROWING_END_CAN_RESHAPE;
  const offset = previous.offsets[settled];
  const parsed = blockParse(normalized.slice(offset));
  const segments = [...previous.segments.slice(0, settled), ...segmentsOf(parsed, settled, streaming, previous.segments)];
  return { normalized, segments: reused(segments, previous.segments), offsets: [...previous.offsets.slice(0, settled), ...blockOffsets(parsed, offset)] };
}

export function createReplySplitter(): (text: string, streaming: boolean) => readonly MarkdownSegment[] {
  let previous: ReplySplit | undefined;
  return (text, streaming) => (previous = growReply(previous, text, streaming)).segments;
}

const parsed = new Lru<string, Token[]>(SEGMENT_CACHE_ENTRIES);
/**
 * The tokens of one markdown segment, with the reply's reference definitions it uses; a settled
 * segment's are cached by key. A streaming segment's key changes with every delta, so caching it
 * would only push settled segments out of the cache.
 */
export function segmentTokens(segment: MarkdownSegment): Token[] {
  const known = parsed.get(segment.key);
  if (known) return known;
  const tokens = parser.parse(segment.source, segment.references ? { references: { ...segment.references } } : {});
  if (segment.settled) parsed.set(segment.key, tokens);
  return tokens;
}

/** Highlighted lines of a code segment once it is settled; a streaming fence stays plain (D45, PC-8). */
export function segmentHighlight(segment: MarkdownSegment): readonly HighlightedLine[] | undefined {
  return segment.kind === 'code' && segment.settled ? highlightCode(segment.code ?? '', segment.lang ?? '') : undefined;
}
