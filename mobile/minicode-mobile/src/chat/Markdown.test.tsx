import { Dimensions, Linking, StyleSheet, type StyleProp, type TextStyle, type ViewStyle } from 'react-native';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import * as Clipboard from 'expo-clipboard';
import { deriveTheme, DEFAULT_APPEARANCE } from '@minicode/theme';
import { FeedLinksProvider, FileOpenProvider } from '@minicode/ui-native';
import { font, radius } from '../theme/type';
import { AppearanceTheme } from '../theme/ThemeProvider';
import { Markdown } from './Markdown';
import { MARKDOWN_INSET } from './markdownNodes';
import { SelectableMessage } from './MessageText';
import { expectInlineCodePill } from '../testing/markdown';

// Render counts are read below each segment's memo boundary (perf.md §3).
const bodies: string[] = [];
const codes: string[] = [];
jest.mock('./markdownNodes', () => {
  const actual = jest.requireActual<typeof import('./markdownNodes')>('./markdownNodes');
  return {
    ...actual,
    MarkdownBody: (props: Parameters<typeof actual.MarkdownBody>[0]) => { bodies.push(props.segment.source); return actual.MarkdownBody(props); },
    CodeBody: (props: Parameters<typeof actual.CodeBody>[0]) => { codes.push(props.segment.source); return actual.CodeBody(props); },
  };
});
const highlights: string[] = [];
// The parser's own module, which ui-native's segments and the export both use.
jest.mock('../../../../packages/ui-native/src/markdown/codeHighlight', () => {
  const actual = jest.requireActual<typeof import('../../../../packages/ui-native/src/markdown/codeHighlight')>('../../../../packages/ui-native/src/markdown/codeHighlight');
  return { ...actual, highlightCode: (code: string, lang: string) => { highlights.push(code); return actual.highlightCode(code, lang); } };
});
/** Whether the text or a Text around it is struck through. */
function struck(node: ReturnType<typeof screen.getByText>): boolean {
  for (let current: typeof node | null = node; current; current = current.parent) {
    if (StyleSheet.flatten(current.props.style)?.textDecorationLine === 'line-through') return true;
  }
  return false;
}
beforeEach(() => { bodies.length = 0; codes.length = 0; highlights.length = 0; });

const theme = deriveTheme(DEFAULT_APPEARANCE);
type Style = ViewStyle & TextStyle;
const flat = (value: unknown): Style => StyleSheet.flatten(value as StyleProp<Style>) ?? {};
const style = (node: { props: { style?: unknown } }) => flat(node.props.style);
function InChat({ text }: { text: string }) {
  return <SelectableMessage.Provider value><Markdown text={text} /></SelectableMessage.Provider>;
}
const selectable = (node: { props: Record<string, unknown>; parent: unknown } | null): unknown => node && (node.props.selectable ?? selectable(node.parent as never));
type Host = { props: Record<string, unknown>; parent: Host | null; children: unknown[] };
/**
 * Whether a touch on `node` is claimed inside the sideways scroller around it. iOS will not scroll
 * a React Native scroll view while a view around it holds the touch.
 */
function claimedInsideScroller(node: Host): boolean {
  let claimed = false;
  for (let current: Host | null = node; current; current = current.parent) {
    if (current.props.horizontal) return claimed;
    if (current.props.onStartShouldSetResponder) claimed = true;
  }
  throw new Error('no sideways scroller around the node');
}
/** Each row's cells, as host Text elements. */
const tableCells = () => screen.getAllByTestId('table-row').map(row => (row as unknown as Host).children as Host[]);
/** An iPhone 13 mini at the default text size. */
function onPhone() {
  return jest.spyOn(Dimensions, 'get').mockReturnValue({ width: 375, height: 812, scale: 3, fontScale: 1 });
}

test('streaming fences remain readable and remote images/HTML are text, never native image sources', async () => {
  await render(<Markdown streaming text={'## Result\n\n**Ready** [docs](https://example.invalid) ![remote](https://example.invalid/image.png)\n\n<script>alert(1)</script>\n\n```ts\nconst value = 1;'} />);
  expect(screen.getByText('Result')).toBeOnTheScreen();
  expect(screen.getByText(/const value = 1;/)).toBeOnTheScreen();
  expect(screen.getByText('<script>alert(1)</script>')).toBeOnTheScreen();
  expect(screen.getByText('[Image: remote]')).toBeOnTheScreen();
  expect(screen.queryAllByRole('image')).toHaveLength(0);
});

// D16, mockup md(). Defects: tables, task lists or file chips flattened to plain text, a code
// block without its numbered lines or highlight colors, links that do not open, a done task struck
// through where the desktop shows only its checked box.
test('markdown renders a table, a task list, a file chip, a link and a numbered highlighted code block', async () => {
  const open = jest.spyOn(Linking, 'openURL').mockResolvedValue(true);
  await render(<InChat text={[
    '| File | State |', '| --- | --- |', '| main.ts | done |', '',
    '- [x] Inspect rows', '- [ ] Verify keyboard', '',
    'Edit `src/App.tsx:12` and read [the guide](https://example.invalid/guide).', '',
    '```ts', 'const answer = compute(42);', 'return answer;', 'let value: Widget = "sample"; // note', '```',
  ].join('\n')} />);
  expect(screen.getByText('File')).toBeOnTheScreen();
  expect(screen.getByText('main.ts')).toBeOnTheScreen();
  expect(screen.getByText('Verify keyboard')).toBeOnTheScreen();
  const [done, todo] = screen.getAllByTestId('list-marker');
  expect(style(done)).toMatchObject({ backgroundColor: theme.fillSelected, width: 18, height: 18 });
  expect(style(todo).backgroundColor).toBeUndefined();
  expect(struck(screen.getByText('Inspect rows'))).toBe(false);
  expect(screen.getByText('src/App.tsx:12')).toBeOnTheScreen();
  expect(screen.getAllByTestId('inline-code')).toHaveLength(1);
  await fireEvent.press(screen.getByText('the guide'));
  expect(open).toHaveBeenCalledWith('https://example.invalid/guide');
  expect(screen.getByText('1')).toBeOnTheScreen();
  expect(screen.getByText('2')).toBeOnTheScreen();
  expect(style(screen.getByText('const'))).toMatchObject({ color: '#ff7b72' });
  expect(style(screen.getByText('compute'))).toMatchObject({ color: '#d2a8ff' });
  expect(style(screen.getByText('42'))).toMatchObject({ color: '#79c0ff' });
  expect(style(screen.getByText('Widget'))).toMatchObject({ color: '#ffa657' });
  expect(style(screen.getByText('"sample"'))).toMatchObject({ color: '#a5d6ff' });
  expect(style(screen.getByText('// note'))).toMatchObject({ color: '#8b949e', fontStyle: 'italic' });
  await fireEvent.press(screen.getByRole('button', { name: 'Copy code' }));
  await act(async () => { for (let turn = 0; turn < 4; turn++) await Promise.resolve(); });
  expect(Clipboard.setStringAsync).toHaveBeenCalledWith('const answer = compute(42);\nreturn answer;\nlet value: Widget = "sample"; // note');
  open.mockRestore();
});

// Defects: a bare URL renders as plain text that does not open, or a file name with a
// country-code suffix becomes a link.
test('bare URLs open like links; file names stay text', async () => {
  const open = jest.spyOn(Linking, 'openURL').mockResolvedValue(true);
  await render(<InChat text={'Install it from https://example.invalid/builds/3b65e9f7, noted in env-friction.md and main.rs.'} />);
  await fireEvent.press(screen.getByRole('link', { name: 'https://example.invalid/builds/3b65e9f7' }));
  expect(open).toHaveBeenCalledWith('https://example.invalid/builds/3b65e9f7');
  expect(screen.getAllByRole('link')).toHaveLength(1);
  open.mockRestore();
});

// Perf test 7 at the segment level and D70. Defects: settled segments re-render on every append;
// a later reference definition leaves the earlier link unresolved; or every segment re-renders.
test('appends re-render only the growing segment; a later reference definition re-renders exactly the segment that uses it', async () => {
  const head = 'See [the docs][guide] first.\n\nNothing to resolve here.\n\nStreaming';
  await render(<Markdown streaming text={head} />);
  expect(screen.getByText(/\[the docs\]\[guide\]/)).toBeOnTheScreen();
  bodies.length = 0;
  let text = head;
  for (let step = 0; step < 10; step++) {
    text += ` word${step}`;
    await screen.rerender(<Markdown streaming text={text} />);
  }
  expect(bodies).toHaveLength(10);
  expect(bodies.every(source => source.startsWith('Streaming'))).toBe(true);
  bodies.length = 0;
  await screen.rerender(<Markdown streaming text={`${text}\n\n[guide]: https://example.invalid/guide`} />);
  expect(screen.getByRole('link', { name: 'the docs' })).toBeOnTheScreen();
  expect(bodies.filter(source => source.startsWith('See'))).toHaveLength(1);
  expect(bodies.filter(source => source.startsWith('Nothing'))).toHaveLength(0);
});

// Perf test 19, D45, D70. Defects: the highlighter runs on an unclosed fence or on every append, or
// a closed fence waits for more text before it highlights.
test('a streaming fence stays plain; its closing fence highlights it once with no further text', async () => {
  await render(<Markdown streaming text={'Code:\n\n```ts\nconst a = 1;'} />);
  await screen.rerender(<Markdown streaming text={'Code:\n\n```ts\nconst a = 1;\nconst b = 2;'} />);
  expect(highlights).toHaveLength(0);
  expect(screen.queryByText('const')).not.toBeOnTheScreen();
  await screen.rerender(<Markdown streaming text={'Code:\n\n```ts\nconst a = 1;\nconst b = 2;\n```'} />);
  expect(StyleSheet.flatten(screen.getAllByText('const')[0].props.style)).toMatchObject({ color: theme.codeKeyword });
  expect(highlights).toEqual(['const a = 1;\nconst b = 2;']);
  codes.length = 0;
  await screen.rerender(<Markdown streaming text={'Code:\n\n```ts\nconst a = 1;\nconst b = 2;\n```\n\nAnd then'} />);
  await screen.rerender(<Markdown text={'Code:\n\n```ts\nconst a = 1;\nconst b = 2;\n```\n\nAnd then done.'} />);
  expect(codes).toHaveLength(0);
  expect(highlights).toHaveLength(1);
});

test('a theme change restyles settled code without highlighting it again', async () => {
  const text = '```ts\nconst themed = build(17); // retained\n```';
  await render(<AppearanceTheme appearance={DEFAULT_APPEARANCE}><Markdown text={text} /></AppearanceTheme>);
  expect(highlights).toEqual(['const themed = build(17); // retained']);
  const before = style(screen.getByTestId('code-block')).backgroundColor;
  const appearance = { hue: 170, saturation: 30, lightness: 15, accent: null };
  await screen.rerender(<AppearanceTheme appearance={appearance}><Markdown text={text} /></AppearanceTheme>);
  expect(style(screen.getByTestId('code-block')).backgroundColor).not.toBe(before);
  expect(style(screen.getByTestId('code-block'))).toMatchObject({ backgroundColor: deriveTheme(appearance).fillSubtle });
  expect(style(screen.getByText('// retained'))).toMatchObject({ color: theme.codeComment, fontStyle: 'italic' });
  expect(highlights).toHaveLength(1);
});

// Owner (2026-10-13): notes, skills and automations show markdown as the chat does. Defects: a
// page outside a chat message drawing inline code as a flat run again, or keeping its text
// selectable, where iOS would copy each pill as U+FFFC instead of its code.
test('outside a chat message, inline code is the pill and text is not selectable', async () => {
  const phone = onPhone();
  try {
    await render(<Markdown text={'Run `git status` first.\n\n```sh\ngit status\n```'} />);
    expectInlineCodePill('git status');
    expect(selectable(screen.getByText('Run '))).toBe(false);
    expect(screen.getByRole('button', { name: 'Copy code' })).toBeOnTheScreen();
  } finally { phone.mockRestore(); }
});

// The owner's report: inline code was a flat, body-size rectangle that ran into its punctuation.
// Defects: the pill loses its padding, radius, background or smaller monospace; it is taller than
// the line, so lines jump; its baseline shift is lost, so it floats above the text; or a paragraph
// that opens with a pill has no text before it, and iOS then drops the paragraph's line height.
test('inline code outside a chat message is the desktop pill: padded, rounded, a smaller monospace, on the text baseline', async () => {
  const phone = onPhone();
  try {
    await render(<Markdown text={'`onSnapshot` keeps tabs in sync; `minicode`, `monocode` and `AtlasIOS`.'} />);
    const pills = screen.getAllByTestId('inline-code');
    expect(pills).toHaveLength(4);
    expect(style(pills[0])).toMatchObject({ paddingHorizontal: 6, paddingVertical: 2, borderRadius: radius.xs, backgroundColor: theme.fillHover, transform: [{ translateY: 1.75 }] });
    const code = style(screen.getByText('onSnapshot'));
    expect(code).toMatchObject({ fontFamily: 'Menlo', fontSize: 13, lineHeight: 17, color: theme.text });
    const paragraph = pills[0].parent!;
    expect(style(paragraph)).toMatchObject({ fontSize: 16, lineHeight: 25 });
    // The pill, 17 + 2 × 2 pt, fits inside the 25 pt line.
    expect(Number(code.lineHeight) + 2 * Number(style(pills[0]).paddingVertical)).toBeLessThan(25);
    // The paragraph opens with the pill's fragments, whose first child is the zero-width space.
    let first = paragraph.props.children[0];
    while (typeof first !== 'string') first = [first.props.children].flat()[0];
    expect(first).toBe('\u200B');
  } finally { phone.mockRestore(); }
});

// Owner (2026-10-14): a long path in a reply drew as flat rectangles, one per line, without the
// radius and padding short code has. Defects: long code as a nested Text run (iOS ignores its
// padding and radius); a pill wider than a line (it wraps inside itself and draws over the lines
// above, seen on the simulator); a piece that loses or repeats characters; a piece not split after
// a separator when one keeps most of the line; a pill styled unlike a short one.
test('long inline code is the same pill as short code, one pill per line, split after its separators', async () => {
  const phone = onPhone();
  try {
    const long = '/var/folders/pc/ntyzcz3j3n7700wrryfr_y800000gp/T/minicode-pi-luna-max-smoke-ebf04b2a.md';
    await render(<Markdown text={`Wrote \`${long}\` from \`short\`.`} />);
    const pills = screen.getAllByTestId('inline-code');
    const texts = pills.map(pill => within(pill).getByText(/./));
    const pieces = texts.map(text => String(text.props.children));
    expect(pieces.at(-1)).toBe('short');
    expect(pieces.slice(0, -1).join('')).toBe(long);
    expect(pieces.slice(1, -2).every(piece => /[-/_.]$/.test(piece))).toBe(true);
    // 13 pt Menlo cells and 6 pt padding each side; the first piece also holds the 14 pt file icon and its 4 pt gap.
    const room = 375 - MARKDOWN_INSET;
    pieces.slice(0, -1).forEach((piece, index) => expect(piece.length * 13 * 1233 / 2048 + 12 + (index === 0 ? 18 : 0)).toBeLessThanOrEqual(room));
    expect(pieces.length).toBeGreaterThan(2);
    for (const pill of pills) expect(style(pill)).toEqual(style(pills.at(-1)!));
    for (const text of texts) {
      expect(style(text)).toEqual(style(texts.at(-1)!));
      expect(text.props.numberOfLines).toBe(1);
    }
    expectInlineCodePill('short');
  } finally { phone.mockRestore(); }
});

// Desktop lists: content indented 24 px, `py-1` items, markers outside the content. Defects: dim,
// tiny bullets; a wide number ("10.") pushing its item's text right of the others; a nested list
// not indented further; a loose list (blank lines between items) spaced as paragraphs.
test('list items indent their content and hang their markers outside it, loose or tight', async () => {
  await render(<InChat text={['- one', '  - nested', '- two', '', '9. nine', '', '10. ten'].join('\n')} />);
  const markers = screen.getAllByTestId('list-marker');
  expect(markers).toHaveLength(5);
  const [bullet, nested] = markers;
  expect(style(bullet)).toMatchObject({ position: 'absolute', right: '100%', backgroundColor: theme.textSecondary });
  expect(style(bullet).width).toBe(style(bullet).height);
  expect(style(bullet).width).toBeGreaterThanOrEqual(6);
  for (const marker of markers) expect(style(marker)).toMatchObject({ position: 'absolute', right: '100%' });
  for (const marker of markers) expect(style(marker.parent!)).toMatchObject({ marginLeft: 24, marginVertical: 4 });
  // The nested item sits inside the outer item, so its indent adds to the outer one's.
  expect(within(bullet.parent!).getByText('nested')).toBeOnTheScreen();
  expect(nested.parent!.parent!.parent).toBe(bullet.parent);
  const [nine, ten] = markers.slice(3);
  expect([nine.props.children, ten.props.children]).toEqual(['9.', '10.']);
  expect(style(nine)).toMatchObject({ color: theme.textSecondary, fontSize: 16, lineHeight: 25 });
  // A loose list's paragraphs add no space of their own.
  expect(style(screen.getByText('ten')).marginTop).toBeUndefined();
  expect(style(screen.getByText('ten')).marginBottom).toBeUndefined();
});

test.each([false, true])('mixed, nested and ordered tasks use read-only themed checkboxes without losing ordinary list text (streaming=%s)', async streaming => {
  await render(<Markdown text={'- [x] **Done** task\n- Ordinary item\n  - [ ] Nested task\n\n3. [X] Ordered task\n4. Ordinary ordered item'} streaming={streaming} />);
  const boxes = screen.getAllByRole('checkbox');
  expect(boxes.map(box => box.props.accessibilityState)).toEqual([{ checked: true, disabled: true }, { checked: false, disabled: true }, { checked: true, disabled: true }]);
  expect(style(boxes[0])).toMatchObject({ backgroundColor: theme.fillSelected, borderRadius: radius.xs });
  expect(style(boxes[1])).toMatchObject({ borderColor: theme.textTertiary });
  expect(screen.getByText('Done')).toBeOnTheScreen();
  expect(screen.getByText('Nested task')).toBeOnTheScreen();
  expect(screen.getByText('Ordered task')).toBeOnTheScreen();
  expect(screen.getByText('Ordinary item')).toBeOnTheScreen();
  expect(screen.getByText('4.')).toBeOnTheScreen();
  expect(screen.queryByText(/\[[ xX]\]/)).not.toBeOnTheScreen();
  expect(boxes.every(box => box.props.onPress === undefined)).toBe(true);
});

// Desktop code blocks: a monospace lowercase 12 px label, 12 px code on 17 px lines, 10 px line
// numbers. Defects: the label in the body font, code lines spaced loosely, numbers as large as code.
test('a code block has the desktop chrome: monospace label, tight code lines and smaller line numbers', async () => {
  await render(<Markdown text={'Intro.\n\n```TS\nconst a = b;\nlet c = d;\n```'} />);
  const block = screen.getByTestId('code-block');
  expect(style(block)).toMatchObject({ marginTop: 16, borderRadius: 10, borderWidth: 1, borderColor: theme.strokeControl, backgroundColor: theme.fillSubtle });
  expect(style(screen.getByText('TS'))).toMatchObject({ fontFamily: 'Menlo', fontSize: 12, textTransform: 'lowercase' });
  const lineNumber = screen.getByText('1');
  expect(style(lineNumber)).toMatchObject({ fontSize: 10.5, color: theme.textFaint });
  // The number sits in its line's Text, inside the block's one Text.
  expect(style(lineNumber.parent!.parent!)).toMatchObject({ fontFamily: 'Menlo', fontSize: 12.5, lineHeight: 18 });
});

test('the code Copy button stands on its own raised surface in the corner, and every code line can scroll clear of it', async () => {
  await render(<Markdown text={'```\ncd /Users/demo/Projects/Personal/minicode/desktop/vendor\n```'} />);
  const copy = screen.getByRole('button', { name: 'Copy code' });
  expect(style(copy)).toMatchObject({ position: 'absolute', top: 6, right: 8, width: 28, height: 28, backgroundColor: theme.surfaceRaise });
  let content = within(screen.getByTestId('code-block')).getAllByText(/cd \/Users/)[0]!.parent;
  while (content && style(content).paddingRight === undefined) content = content.parent;
  expect(style(content!)).toMatchObject({ paddingLeft: 12, paddingRight: 8 + 28 + 8 });
});

// The before screenshot: each row was its own flex row sized by its cells, so columns drifted
// apart. Defects: a row's cells sized by their own text again, an empty cell with no height, a
// header with the background the desktop does not draw, a column alignment ignored.
test('a table gives every row the same column widths, so its columns line up', async () => {
  const phone = onPhone();
  try {
    await render(<Markdown text={['| File | State | Note |', '| --- | :---: | ---: |', '| `main.ts` | done | |', '| src/components/Sidebar.tsx | in review | a longer note |'].join('\n')} />);
    const rows = tableCells();
    expect(rows.map(row => row.length)).toEqual([3, 3, 3]);
    for (let column = 0; column < 3; column++) {
      const bases = rows.map(row => style(row[column]!).flexBasis);
      expect(new Set(bases).size).toBe(1);
      expect(rows.every(row => style(row[column]!).flexGrow === bases[0])).toBe(true);
    }
    for (const row of rows) for (const cell of row) {
      expect(style(cell)).toMatchObject({ lineHeight: 20, paddingVertical: 8, paddingHorizontal: 10, fontSize: 13.5, color: theme.text });
      expect(cell.props.numberOfLines).toBeUndefined();
    }
    expect(style(rows[0]![0]!)).toMatchObject({ fontWeight: '600' });
    expect(style(rows[0]![0]!).backgroundColor).toBeUndefined();
    expect(style(rows[1]![1]!)).toMatchObject({ textAlign: 'center' });
    expect(style(rows[2]![2]!)).toMatchObject({ textAlign: 'right' });
    expect(within(rows[2]![0] as never).getByText('src/components/Sidebar.tsx')).toBeOnTheScreen();
    expect(rows[1]![2]!.props.children).toBe('\u200B');
  } finally { phone.mockRestore(); }
});

function LinkedReply({ text, open }: { text: string; open: (path: string) => void }) {
  return <FeedLinksProvider active={false} call={jest.fn()} env="synthetic" cwd="/workspace"
    colors={{ ink: theme.link, surface: theme.bg, open: theme.done, merged: theme.command, closed: theme.failed, draft: theme.textTertiary, running: theme.textSecondary }}>
    <FileOpenProvider value={{ openReference: open, openFile: jest.fn() }}><InChat text={text} /></FileOpenProvider>
  </FeedLinksProvider>;
}

test('emphasis inside a folder, HTML, service or unknown web link keeps the link color and body size', async () => {
  const open = jest.fn();
  await render(<LinkedReply open={open} text={[
    '[**Open all three interactive iPhone mockups**](/mockups/index.html)',
    '[*Project folder*](/workspace/docs/)',
    '[**Review**](https://github.com/acme/demo/pull/42)',
    '[***Reference***](https://example.org/guide)', '**Outside**',
  ].join('\n\n')} />);
  const mockups = screen.getByText('Open all three interactive iPhone mockups');
  expect(style(mockups)).toMatchObject({ fontWeight: 'semibold', color: theme.link, fontSize: font.body });
  for (const label of ['Project folder', 'Review', 'Reference']) expect(style(screen.getByText(label)).color).toBe(theme.link);
  expect(style(screen.getByText('Outside')).color).toBe(theme.text);
  const fileMarks = screen.getAllByTestId('website-mark-file', { includeHiddenElements: true });
  expect(fileMarks).toHaveLength(2);
  for (const mark of fileMarks) expect(mark).toHaveStyle({ width: 24, height: 18 });
  await fireEvent.press(mockups);
  expect(open).toHaveBeenCalledWith('/mockups/index.html');
});

test('a filename used as a web label has one tap target and never opens a local file', async () => {
  const web = jest.spyOn(Linking, 'openURL').mockResolvedValue(true);
  const open = jest.fn();
  try {
    await render(<LinkedReply open={open} text={'See [`main.rs`](https://example.org/src/main.rs).'} />);
    const label = screen.getByText('main.rs');
    await fireEvent.press(label);
    expect(open).not.toHaveBeenCalled();
    expect(web).toHaveBeenCalledWith('https://example.org/src/main.rs');
    expect(style(label)).toMatchObject({ fontFamily: 'Menlo', color: theme.link });
    expect(screen.getByText(/^See /).props.accessibilityActions).toEqual([{ name: 'open-link-0', label: 'Open main.rs' }]);
  } finally { web.mockRestore(); }
});

test('a file URL stays readable without a link action outside the workspace preview context', async () => {
  await render(<Markdown text={'[**Guide**][guide]\n\n[guide]: file:///repo/guide.md'} />);
  expect(screen.queryByRole('link')).toBeNull();
  expect(screen.getByText(/Guide.*file:\/\/\/repo\/guide\.md/)).toBeOnTheScreen();
});

test('local file URLs and reference definitions open the session preview, never a phone URL or another host', async () => {
  const open = jest.fn();
  const web = jest.spyOn(Linking, 'openURL').mockResolvedValue(true);
  try {
    await render(<LinkedReply open={open} text={[
      '[main.rs](file:///My%20Project/src/main.rs#L2) and [config.json][config].',
      '[external](file://other.example/share/foo.rs) and [invalid](javascript:void(0))',
      '[config]: file://localhost/repo/config.json:11',
    ].join('\n\n')} />);
    await fireEvent.press(screen.getByText('main.rs'));
    await fireEvent.press(screen.getByText('config.json'));
    expect(open.mock.calls).toEqual([['/My Project/src/main.rs', { line: 2 }], ['/repo/config.json', { line: 11 }]]);
    expect(web).not.toHaveBeenCalled();
    expect(screen.getAllByRole('link')).toHaveLength(2);
  } finally { web.mockRestore(); }
});

test('file references in selectable text use their file icons and open paths with source positions', async () => {
  const open = jest.fn();
  await render(<LinkedReply open={open} text={'[**main.rs**](src/main.rs#L4) and `ui/view.tsx:8:2` and /repo/test.py:9. See [`Cargo.toml`](crates/Cargo.toml).'} />);
  for (const type of ['rust', 'react_ts', 'python', 'toml']) {
    expect(screen.getByTestId(`file-mark-${type}`, { includeHiddenElements: true })).toHaveStyle({ width: 24, height: 18 });
  }
  for (const label of ['main.rs', 'ui/view.tsx:8:2', '/repo/test.py:9', 'Cargo.toml']) await fireEvent.press(screen.getByText(label));
  expect(open.mock.calls).toEqual([['/workspace/src/main.rs', { line: 4 }], ['ui/view.tsx', { line: 8, column: 2 }], ['/repo/test.py', { line: 9 }], ['/workspace/crates/Cargo.toml']]);
  expect(screen.getByText(/\. See /).props.accessibilityActions).toHaveLength(4);
});

test('local video and spaced paths in selectable replies route to the session file preview', async () => {
  const open = jest.fn();
  await render(<LinkedReply open={open} text={'Saved /Users/me/Movies/demo.mp4 and `docs/My Guide.md:5` and [clip](file:///Users/me/My%20Videos/clip.mov).'} />);
  await fireEvent.press(screen.getByText('/Users/me/Movies/demo.mp4'));
  await fireEvent.press(screen.getByText('docs/My Guide.md:5'));
  await fireEvent.press(screen.getByText('clip'));
  expect(open.mock.calls).toEqual([
    ['/Users/me/Movies/demo.mp4'],
    ['docs/My Guide.md', { line: 5 }],
    ['/Users/me/My Videos/clip.mov'],
  ]);
});

test('compact work items fit side by side and readable link text keeps its original characters', async () => {
  const phone = onPhone();
  try {
    await render(<FeedLinksProvider active={false} call={jest.fn()} env="synthetic" cwd="/workspace"
      colors={{ ink: theme.link, surface: theme.bg, open: theme.done, merged: theme.command, closed: theme.failed, draft: theme.textTertiary, running: theme.textSecondary }}>
      <InChat text={'| PR | Issue |\n| --- | --- |\n| https://github.com/acme/project/pull/42 | https://github.com/acme/project/issues/7 |\n\nhttps://www.example.org/café'} />
    </FeedLinksProvider>);
    expect(screen.getByText('PR #42')).toBeOnTheScreen();
    expect(screen.getByText('Issue #7')).toBeOnTheScreen();
    expect(screen.queryByTestId('table-scroll')).toBeNull();
    expect(screen.getByText('example.org/café')).toBeOnTheScreen();
  } finally { phone.mockRestore(); }
});

test('chat table links have no leading mark and keep their full tap and accessibility targets', async () => {
  const phone = onPhone();
  const open = jest.spyOn(Linking, 'openURL').mockResolvedValue(true);
  const label = 'Synthetic Playground and AgentGateway';
  const privateUrl = 'https://sandbox.invalid/playground';
  const knownUrl = 'https://x.com/synthetic';
  const status = 'Available in staging after the validation job finishes.';
  try {
    await render(<FeedLinksProvider active={false} call={jest.fn()} env="synthetic" cwd="/workspace"
      colors={{ ink: theme.link, surface: theme.bg, open: theme.done, merged: theme.command, closed: theme.failed, draft: theme.textTertiary, running: theme.textSecondary }}>
      <InChat text={[
        '| Link | Status |', '| :--- | --- |',
        `| [${label}](${privateUrl}) | **Available** in \`staging\` after the validation job finishes. |`,
        `| [Sample Dashboard](${knownUrl}) | Ready |`, '', `[Outside the table](${knownUrl})`,
      ].join('\n')} />
    </FeedLinksProvider>);

    const table = within(screen.getByTestId('table'));
    expect(table.queryAllByTestId(/^website-mark-/, { includeHiddenElements: true })).toHaveLength(0);
    expect(screen.getByTestId('website-mark-x', { includeHiddenElements: true })).toBeOnTheScreen();
    const [[heading], [linkCell, statusCell]] = screen.getAllByTestId('table-row').map(row => row.children.filter(child => typeof child !== 'string'));
    expect(style(linkCell!)).toMatchObject({ paddingHorizontal: style(heading!).paddingHorizontal, fontSize: style(heading!).fontSize });
    expect(linkCell!.props.numberOfLines).toBeUndefined();
    const link = table.getByRole('link', { name: label });
    expect(link).toHaveTextContent(label, { exact: true });
    expect(style(link)).toMatchObject({ color: theme.link, fontSize: style(heading!).fontSize });
    expect(linkCell!.props.accessibilityLabel).toBe(label);
    expect(linkCell!.props.accessibilityActions).toEqual([{ name: 'open-link-0', label: `Open ${label}` }]);
    await fireEvent.press(link);
    await fireEvent(linkCell!, 'accessibilityAction', { nativeEvent: { actionName: 'open-link-0' } });
    await fireEvent.press(table.getByRole('link', { name: 'Sample Dashboard' }));
    expect(open.mock.calls).toEqual([[privateUrl], [privateUrl], [knownUrl]]);

    expect(statusCell!.props.numberOfLines).toBeUndefined();
    expect(statusCell!.props.accessibilityLabel).toBe(status);
    expect(style(table.getByText('Available')).fontWeight).toBe('semibold');
    expect(style(table.getByText('staging'))).toMatchObject({ fontFamily: 'Menlo', backgroundColor: theme.fillHover });
  } finally {
    phone.mockRestore();
    open.mockRestore();
  }
});

// The owner's report (2026-10-14): a Test | Result table ran past the screen with its Result
// column cut off, and it would not scroll. Defects: cells that never wrap, so a sentence makes its
// column as wide as itself; a table that fits put in a scroller anyway; a table wider than the
// text with no scroller; or a scroller whose touches the message around it takes, which iOS
// answers by not scrolling.
test('a table wraps long cells to fit the text, and scrolls sideways only when its columns cannot fit', async () => {
  const phone = onPhone();
  try {
    const room = 375 - MARKDOWN_INSET;
    await render(<InChat text={['| Test | Result |', '| --- | --- |',
      '| Upload | about 2 GB of logs went up in one piece, correct and complete on the first try |', '| Resume | correct and passing |'].join('\n')} />);
    expect(screen.getByTestId('table')).toBeOnTheScreen();
    expect(screen.queryByTestId('table-scroll')).not.toBeOnTheScreen();
    const [test, result] = tableCells()[0]!.map(cell => Number(style(cell).flexBasis));
    expect(result).toBeGreaterThan(test!);
    expect(test! + result!).toBeLessThanOrEqual(room);

    const prose = 'a sentence long enough that it has to wrap onto several lines';
    await render(<InChat text={['| One | Two | Three | Four |', '| --- | --- | --- | --- |', `| ${prose} | ${prose} | ${prose} | ${prose} |`].join('\n')} />);
    const scroll = screen.getByTestId('table-scroll');
    expect(scroll.props.horizontal).toBe(true);
    expect(scroll.props.showsHorizontalScrollIndicator).toBe(false);
    // Out to the transcript's edges, its first column on the text's edge.
    expect(style(scroll)).toMatchObject({ marginHorizontal: -18 });
    expect(style(within(scroll).getByTestId('table').parent!)).toMatchObject({ paddingHorizontal: 18 });
    const widths = tableCells()[0]!.map(cell => Number(style(cell).width));
    expect(widths.reduce((total, width) => total + width, 0)).toBeGreaterThan(room);
    const cell = within(scroll).getAllByText(prose)[0]!;
    expect(claimedInsideScroller(cell as unknown as Host)).toBe(true);
  } finally { phone.mockRestore(); }
});

// The same touch rule as a table's. Defect: the message takes every touch on a code block, so
// iOS will not scroll a long line into view.
test('a code block in a message scrolls sideways and its text is plain selectable text, never a native text view whose every highlighted span is an unrecycled view', async () => {
  await render(<InChat text={'```ts\nconst answer = compute(42);\n```'} />);
  const code = screen.getByText('const');
  expect(claimedInsideScroller(code as unknown as Host)).toBe(true);
  expect(selectable(code as never)).toBe(true);
  expect(screen.getByText(/answer = compute/).props.uiTextView).toBeUndefined();
});

test('reply prose inside a chat message is a native text view, so a long press selects a range instead of opening a menu', async () => {
  await render(<InChat text={'Run `git status` first.\n\n## Then\n\n- `pnpm test` passes'} />);
  for (const text of [/^Run /, 'Then', /passes$/]) expect(screen.getByText(text).props).toMatchObject({ selectable: true, uiTextView: true });
});

test('inline code in a chat message is a monospace span of its text tinted like the pill, so a copy holds the code and never U+FFFC', async () => {
  const opened = jest.fn();
  await render(<FileOpenProvider value={{ openReference: opened } as never}><InChat text={'Run `git status` in `src/main.ts` first.'} /></FileOpenProvider>);
  const paragraph = screen.getByText(/^Run /);
  expect(paragraph).toHaveTextContent('Run git status in src/main.ts first.', { exact: true });
  expect(within(paragraph).queryAllByTestId('inline-code').map(code => code.type)).toEqual(['RCTText', 'RCTText']);
  expect(style(screen.getByText('git status'))).toMatchObject({ fontFamily: 'Menlo', fontSize: 13, color: theme.text, backgroundColor: theme.fillHover });
  await fireEvent.press(screen.getByText('src/main.ts'));
  expect(opened).toHaveBeenCalledWith('src/main.ts');
});

test('message text reads to VoiceOver as static text with its links as actions, since a native text view hides its link spans', async () => {
  const opened = jest.fn();
  const openURL = jest.spyOn(Linking, 'openURL').mockResolvedValue(true);
  try {
    await render(<FileOpenProvider value={{ openReference: opened } as never}><InChat text={'See the [refresh docs](https://example.com/docs) and `src/main.ts` first.\n\n## Then'} /></FileOpenProvider>);
    const paragraph = screen.getByText(/^See the /);
    expect(paragraph.props).toMatchObject({ accessible: true, accessibilityRole: 'text', accessibilityLabel: 'See the refresh docs and src/main.ts first.' });
    expect(paragraph.props.accessibilityActions).toEqual([{ name: 'open-link-0', label: 'Open refresh docs' }, { name: 'open-link-1', label: 'Open src/main.ts' }]);
    await fireEvent(paragraph, 'accessibilityAction', { nativeEvent: { actionName: 'open-link-0' } });
    await fireEvent(paragraph, 'accessibilityAction', { nativeEvent: { actionName: 'open-link-1' } });
    expect(openURL).toHaveBeenCalledWith('https://example.com/docs');
    expect(opened).toHaveBeenCalledWith('src/main.ts');
    expect(screen.getByText('Then').props).toMatchObject({ accessible: true, accessibilityRole: 'header', accessibilityLabel: 'Then' });
  } finally { openURL.mockRestore(); }
});

// The desktop's spacing between blocks. Defects: a reply that starts or ends with space, a list
// pushed away from the paragraph that introduces it, a heading as close to the text above as
// paragraphs are to each other.
test('blocks are spaced by the space above each, as the desktop spaces them', async () => {
  await render(<Markdown text={['First.', '', 'Second.', '', '- item', '', '## Title', '', 'Under.'].join('\n')} />);
  // Each run of text sits in its block's Text, which carries the space.
  const block = (text: string) => style(screen.getByText(text).parent!);
  expect(block('First.').marginTop).toBeUndefined();
  expect(block('Second.')).toMatchObject({ marginTop: 16 });
  expect(style(screen.getByTestId('list-marker').parent!.parent!)).toMatchObject({ marginTop: 8 });
  expect(block('Title')).toMatchObject({ marginTop: 24, fontSize: 20, lineHeight: 26, fontWeight: '600' });
  expect(block('Under.')).toMatchObject({ marginTop: 16 });
});

// Parity with the desktop's prose paths. Defects: a plain absolute path left as text while the
// same path in backticks is a file pill, the sentence's period swallowed into the pill, a path
// inside a fence, a URL or a link drawn as a pill, a folder drawn as a file.
test('a file path in prose shows as the inline code file pill, and only there', async () => {
  await render(<Markdown text={[
    'The index is at /Users/me/site/index.html. Notes are in ~/notes/todo.md, too.', '',
    '```', '/Users/me/site/fenced.html', '```', '',
    'See https://example.invalid/site/page.html, [/Users/me/site/linked.html](https://example.invalid) and /Users/me/Projects/mocks.',
  ].join('\n')} />);
  expect(screen.getAllByTestId('inline-code').map(pill => within(pill).getByText(/./).props.children)).toEqual(['/Users/me/site/index.html', '~/notes/todo.md']);
  expectInlineCodePill('/Users/me/site/index.html');
  expect(screen.getByText('. Notes are in ')).toBeOnTheScreen();
  expect(screen.getByText(', too.')).toBeOnTheScreen();
});
