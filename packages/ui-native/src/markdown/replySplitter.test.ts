import { createReplySplitter, splitReply, type MarkdownSegment } from './segments';

const FRAGMENTS = [
  'A paragraph with **bold**, `code` and [a link](https://example.com).\n\n',
  'A line that continues\nonto a second line.\n\n',
  'Setext heading\n===\n\n',
  'Setext two\n---\n\n',
  '# Heading\n\n',
  '    indented code\n    more code\n\n',
  '\tTabbed code\n\n',
  '> A quote\n> that goes on\n\n',
  '> Quote then lazy\ncontinuation\n\n',
  '- one\n- two\n\n',
  '- loose\n\n- items\n\n',
  '1. first\n2. second\n\n',
  '- item\n\n  continued paragraph\n\n',
  '- [x] done\n- [ ] open\n\n',
  '| a | b |\n| - | - |\n| 1 | 2 |\n\n',
  '```ts\nconst x = 1;\n```\n\n',
  '~~~\nliteral **text**\n~~~\n\n',
  '```markdown\n# inside\n\n- list\n```\n\n',
  '<div>\n\nInside a div\n\n</div>\n\n',
  'Text with a [reference][ref].\n\n',
  '[ref]: https://example.com/ref\n\n',
  'Read src/app/main.ts and `notes.md` first.\n\n',
  '***\n\n',
  'Trailing spaces  \nhard break\n\n',
  '\n\n\n',
  'Windows line\r\nendings\r\n\r\n',
  'Unfinished **emphasis and [link](https://example',
  '```sh\nunclosed fence\n',
];

function generator(seed: number) {
  let state = seed;
  return (below: number) => {
    state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
    return state % below;
  };
}

function expectSameRenders(grown: readonly MarkdownSegment[], whole: readonly MarkdownSegment[], grownBefore: readonly MarkdownSegment[] | undefined, wholeBefore: readonly MarkdownSegment[] | undefined) {
  expect(grown).toEqual(whole);
  expect(grown === grownBefore).toBe(whole === wholeBefore);
  grown.forEach((segment, index) => expect(segment === grownBefore?.[index]).toBe(whole[index] === wholeBefore?.[index]));
}

describe('the reply splitter', () => {
  it('gives splitReply\'s segments, and reuses the same ones, for every prefix of generated replies', () => {
    const random = generator(46381);
    let compared = 0;
    for (let reply = 0; reply < 140; reply++) {
      let text = '';
      for (let index = 0, count = 6 + random(10); index < count; index++) text += FRAGMENTS[random(FRAGMENTS.length)];
      const grow = createReplySplitter();
      let grown: readonly MarkdownSegment[] | undefined;
      let whole: readonly MarkdownSegment[] | undefined;
      for (let end = 0; end <= text.length; end += reply % 3 === 0 ? 1 : 1 + random(24)) {
        const prefix = text.slice(0, end);
        const nextGrown = grow(prefix, true);
        const nextWhole = splitReply(prefix, true, whole);
        expectSameRenders(nextGrown, nextWhole, grown, whole);
        grown = nextGrown;
        whole = nextWhole;
        compared++;
      }
      expectSameRenders(grow(text, false), splitReply(text, false, whole), grown, whole);
    }
    expect(compared).toBeGreaterThan(10_000);
  });

  it.each([
    ['a list that a later item joins across a blank line', 'Intro.\n\nMore.\n\nAgain.\n\n- a\n\n', '- b\n'],
    ['a paragraph that becomes a setext heading', 'Intro.\n\nMore.\n\nAgain.\n\nTitle\n', '===\n'],
    ['a paragraph that becomes a table', 'Intro.\n\nMore.\n\nAgain.\n\n| a | b |\n', '| - | - |\n| 1 | 2 |\n'],
    ['a late reference definition', 'See [the docs][docs].\n\nIntro.\n\nMore.\n\nAgain.\n\n', '[docs]: https://example.com\n'],
    ['carriage returns', 'Intro.\r\n\r\nMore.\r\n\r\nAgain.\r\n\r\nLast.\r\n\r\n', 'Tail.\r\n'],
  ])('splits %s, and what follows it, as splitReply does', (_, before, after) => {
    const grow = createReplySplitter();
    grow(before, true);
    let later = `${before}${after}`;
    for (const paragraph of ['', '\nMore.', '\n\nStill more.', '\n\nAnd more.', '\n\nNearly.', '\n\nThe end.\n']) {
      later += paragraph;
      expect(grow(later, true)).toEqual(splitReply(later, true));
    }
    expect(grow(later, false)).toEqual(splitReply(later, false));
  });

  it('splits again from scratch when the text is replaced or shortened', () => {
    const grow = createReplySplitter();
    const a = 'One.\n\nTwo.\n\nThree.\n\nFour.\n\nFive.\n\n';
    grow(a, true);
    expect(grow(a.slice(0, 12), true)).toEqual(splitReply(a.slice(0, 12), true));
    expect(grow('Other.\n\n- list\n', true)).toEqual(splitReply('Other.\n\n- list\n', true));
  });
});
