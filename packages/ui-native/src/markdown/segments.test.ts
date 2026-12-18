import MarkdownIt from 'markdown-it';
import { HIGHLIGHT_CACHE_ENTRIES, highlightCode } from './codeHighlight';
import { SEGMENT_CACHE_ENTRIES, segmentHighlight, segmentTokens, splitReply } from './segments';

const reply = [
  '## Summary', '',
  'The **sidebar** keeps `src/App.tsx` in view.', '',
  '- one', '- two', '',
  '| a | b |', '| - | - |', '| 1 | 2 |', '',
  '```ts', 'const answer = compute(42);', '```', '',
  'Done.',
].join('\n');

// D44: one parse, top-level blocks by token line maps. Defect: blocks merged or split, so a
// streaming append re-renders settled content.
test('a reply splits into its top-level blocks with stable ids', () => {
  const segments = splitReply(reply, false);
  expect(segments.map(segment => [segment.id, segment.kind, segment.source.split('\n')[0]])).toEqual([
    ['segment:0', 'markdown', '## Summary'],
    ['segment:1', 'markdown', 'The **sidebar** keeps `src/App.tsx` in view.'],
    ['segment:2', 'markdown', '- one'],
    ['segment:3', 'markdown', '| a | b |'],
    ['segment:4', 'code', '```ts'],
    ['segment:5', 'markdown', 'Done.'],
  ]);
  expect(segments[4]).toMatchObject({ lang: 'ts', code: 'const answer = compute(42);', settled: true });
  expect(segments.every(segment => segment.settled)).toBe(true);
  expect(splitReply(reply, false, segments)).toBe(segments);
});

// The split parses blocks only (no inline rules). Defect: an inline pass that changes what the
// split reads (top-level tokens, their lines, a fence's info and code, reference definitions), as
// a markdown-it upgrade could, so segments differ from a full parse's. Every prefix of a reply,
// as it streams, plus shapes whose blocks depend on later lines.
test('the split reads the same blocks a full parse makes', () => {
  const full = new MarkdownIt({ html: false, linkify: false });
  const blocksOnly = new MarkdownIt({ html: false, linkify: false });
  blocksOnly.core.ruler.disable(['inline', 'text_join']);
  const shape = (md: MarkdownIt, text: string) => {
    const env: { references?: object } = {};
    const tokens = md.parse(text, env).filter(token => token.level === 0 && token.map && token.nesting !== -1);
    return { blocks: tokens.map(token => [token.type, token.map, token.markup, token.info, token.content]), references: env.references };
  };
  const edges = [
    'Title\n===\n\npara', 'Title\n---', 'lazy\n> quote\ncontinues', '- a\n\n  b\n- c', '1. one\n2) two', '    indented code\n\npara',
    '[x]: /url "title"\n\nSee [x] and [y].\n\n[y]: <other>', '| a |\n|---|\n| `b|c` |', '~~~js\nopen fence', '<div>html off</div>', 'a  \nhard break\\\nescape',
  ];
  const long = `${reply}\n\n> quoted **bold** and [link](https://example.com)\n\n${reply.replace('```ts', '~~~').replace('```', '~~~')}`;
  for (const text of [...Array.from({ length: Math.ceil(long.length / 7) }, (_, index) => long.slice(0, (index + 1) * 7)), ...edges]) {
    expect(shape(blocksOnly, text)).toEqual(shape(full, text));
  }
});

// D44, perf test 7's data half. Defect: earlier segments get new objects on every append.
test('streaming changes only the last segment', () => {
  const start = splitReply('First paragraph.\n\nSecond', true);
  expect(start.map(segment => segment.settled)).toEqual([true, false]);
  const next = splitReply('First paragraph.\n\nSecond grows', true, start);
  expect(next[0]).toBe(start[0]);
  expect(next[1]).not.toBe(start[1]);
  expect(next[1].source).toBe('Second grows');
  const done = splitReply('First paragraph.\n\nSecond grows', false, next);
  expect(done[0]).toBe(start[0]);
  expect(done[1]).toMatchObject({ source: 'Second grows', settled: true });
});

// D70. Defects: a later reference definition leaves the segment that uses it rendering a dead
// link, or re-keys segments that do not use it.
test('a later reference definition re-keys exactly the segment that uses it', () => {
  const before = splitReply('See [the docs][docs].\n\nPlain words.\n\nTail', true);
  expect(segmentTokens(before[0]).some(token => token.children?.some(child => child.type === 'link_open'))).toBe(false);
  const after = splitReply('See [the docs][docs].\n\nPlain words.\n\n[Docs]: https://example.com/docs\n\nTail', true, before);
  expect(after[0]).not.toBe(before[0]);
  expect(after[0].source).toBe(before[0].source);
  expect(after[0].references).toEqual({ DOCS: { href: 'https://example.com/docs', title: '' } });
  expect(after[1]).toBe(before[1]);
  const link = segmentTokens(after[0]).flatMap(token => token.children ?? []).find(child => child.type === 'link_open');
  expect(link?.attrGet('href')).toBe('https://example.com/docs');
  expect(segmentTokens(after[0])).toBe(segmentTokens(after[0]));
});

// D45, perf test 19. Defects: highlighting runs on every append or on an unclosed fence, or the
// closing fence changes the code and so cannot settle in place.
test('a fence highlights once it closes, without its code changing', () => {
  const open = splitReply('Intro\n\n```ts\nconst a = load(1);\n', true);
  expect(open[1]).toMatchObject({ kind: 'code', settled: false, code: 'const a = load(1);' });
  expect(segmentHighlight(open[1])).toBeUndefined();
  const closed = splitReply('Intro\n\n```ts\nconst a = load(1);\n```', true, open);
  expect(closed[0]).toBe(open[0]);
  expect(closed[1]).toMatchObject({ kind: 'code', settled: true, code: 'const a = load(1);' });
  expect(closed[1].key).not.toBe(open[1].key);
  const lines = segmentHighlight(closed[1]);
  expect(lines).toEqual([[{ text: 'const', kind: 'k' }, { text: ' a = ' }, { text: 'load', kind: 'f' }, { text: '(' }, { text: '1', kind: 'n' }, { text: ');' }]]);
  expect(segmentHighlight(splitReply('Intro\n\n```ts\nconst a = load(1);\n```\n\nMore', true, closed)[1])).toBe(lines);
  // A reply that ends inside a fence is final once the turn stops.
  expect(splitReply('```sh\necho hi\n', false)[0].settled).toBe(true);
});

// The mockup's hl() rules. Defect: a token class misread (comment as code, call as type).
test('the highlighter follows the mockup rules per language family', () => {
  expect(highlightCode('let s = "x" // note', 'rs')[0]).toEqual([{ text: 'let', kind: 'k' }, { text: ' s = ' }, { text: '"x"', kind: 's' }, { text: ' ' }, { text: '// note', kind: 'c' }]);
  expect(highlightCode('def run(): # go', 'python')[0]).toEqual([{ text: 'def', kind: 'k' }, { text: ' ' }, { text: 'run', kind: 'f' }, { text: '(): ' }, { text: '# go', kind: 'c' }]);
  expect(highlightCode('x: Vec<u8>', 'rust')[0]).toEqual([{ text: 'x: ' }, { text: 'Vec', kind: 't' }, { text: '<u8>' }]);
  expect(highlightCode('a\nb', 'txt')).toHaveLength(2);
});

// PC-18: both caches hold 256 entries. Defect: unbounded growth.
test('highlight and segment caches evict their oldest entry past 256', () => {
  expect([HIGHLIGHT_CACHE_ENTRIES, SEGMENT_CACHE_ENTRIES]).toEqual([256, 256]);
  const first = highlightCode('first()', 'js');
  for (let index = 0; index < 255; index++) highlightCode(`line${index}()`, 'js');
  expect(highlightCode('first()', 'js')).toBe(first);
  for (let index = 0; index < 256; index++) highlightCode(`other${index}()`, 'js');
  expect(highlightCode('first()', 'js')).not.toBe(first);
  const [segment] = splitReply('Cached paragraph.', false);
  const tokens = segmentTokens(segment);
  for (let index = 0; index < 256; index++) segmentTokens(splitReply(`Paragraph ${index}.`, false)[0]);
  expect(segmentTokens(segment)).not.toBe(tokens);
  expect(segmentTokens(segment)).toEqual(tokens);
});

// PC-18. Defect: each streamed delta's growing segment, whose key never repeats, enters the cache
// and a long stream pushes every settled segment out, so reopened chats parse them again.
test('a streaming segment never enters the segment cache', () => {
  const [settled] = splitReply('A settled paragraph.', false);
  const tokens = segmentTokens(settled);
  let text = 'Growing';
  for (let index = 0; index < SEGMENT_CACHE_ENTRIES + 44; index++) {
    text += ` word${index}`;
    const [streaming] = splitReply(text, true);
    expect(streaming.settled).toBe(false);
    expect(segmentTokens(streaming)).not.toBe(segmentTokens(streaming));
  }
  expect(segmentTokens(settled)).toBe(tokens);
});

test.each([false, true])('task items carry checked state without literal markers in mixed, nested, loose and ordered lists (streaming=%s)', streaming => {
  const source = '- [x] **Done** task\n- Ordinary item\n  - [ ] Nested task\n\n- [X] Loose task\n\n  Second paragraph [x] stays.\n\n3. [ ] Ordered task\n4. Ordinary ordered item';
  const tokens = splitReply(source, streaming).flatMap(segmentTokens);
  expect(tokens.filter(token => token.type === 'list_item_open').map(token => token.attrGet('data-task-checked'))).toEqual(['true', null, 'false', 'true', 'false', null]);
  expect(tokens.filter(token => token.type === 'inline').map(token => token.content)).toEqual(['**Done** task', 'Ordinary item', 'Nested task', 'Loose task', 'Second paragraph [x] stays.', 'Ordered task', 'Ordinary ordered item']);
  expect(tokens.flatMap(token => token.children ?? []).some(token => token.type === 'strong_open')).toBe(true);
  expect(splitReply(source, streaming).map(segment => segment.source).join('\n')).toContain('[x] **Done**');
});

test('task parsing preserves literal brackets outside the first list paragraph and incomplete markers', () => {
  const source = '[x] Prose stays.\n\n- \\[x] Escaped marker\n- `[x]` Inline code\n- [x](https://example.invalid) link\n- [x]missing space\n- [~] Unknown marker\n- [x\n\n> [ ] Quoted prose\n\n```txt\n- [x] Fenced text\n```';
  const tokens = splitReply(source, false).filter(segment => segment.kind === 'markdown').flatMap(segmentTokens);
  expect(tokens.filter(token => token.type === 'list_item_open').every(token => token.attrGet('data-task-checked') === null)).toBe(true);
  expect(tokens.filter(token => token.type === 'inline').map(token => token.content)).toEqual(['[x] Prose stays.', '\\[x] Escaped marker', '`[x]` Inline code', '[x](https://example.invalid) link', '[x]missing space', '[~] Unknown marker', '[x', '[ ] Quoted prose']);
});

test('a streaming task gains state only when its marker completes and keeps the cached settled tokens intact', () => {
  const [partial] = splitReply('- [x', true);
  expect(segmentTokens(partial).find(token => token.type === 'list_item_open')?.attrGet('data-task-checked')).toBeNull();
  const [complete] = splitReply('- [x] Finished task', false, [partial]);
  const tokens = segmentTokens(complete);
  expect(tokens.find(token => token.type === 'list_item_open')?.attrGet('data-task-checked')).toBe('true');
  expect(tokens.find(token => token.type === 'inline')?.content).toBe('Finished task');
  expect(segmentTokens(complete)).toBe(tokens);
});
