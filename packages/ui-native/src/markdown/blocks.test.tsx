import { Linking, Text, View, StyleSheet, type StyleProp, type TextProps, type TextStyle, type ViewStyle } from 'react-native';
import { fireEvent, render, screen, within } from '@testing-library/react-native';
import { codeScroll, markdownBlocks, type MarkdownAlertProps, type MarkdownCodeBlockProps, type MarkdownKit, type MarkdownPill, type MarkdownStyles } from './blocks';
import { FeedLinksProvider } from './feedLinks';
import { splitReply } from './segments';
import { SYSTEM_FONT } from './tableWidths';

type Style = ViewStyle & TextStyle;
const style = (node: { props: { style?: unknown } }): Style => StyleSheet.flatten(node.props.style as StyleProp<Style>) ?? {};
type Host = { props: Record<string, unknown>; parent: Host | null; children: unknown[] };
/** Whether a touch on `node` is claimed inside the sideways scroller around it, which iOS needs to scroll it inside a pressable message. */
function claimedInsideScroller(node: Host): boolean {
  let claimed = false;
  for (let current: Host | null = node; current; current = current.parent) {
    if (current.props.horizontal) return claimed;
    if (current.props.onStartShouldSetResponder) claimed = true;
  }
  throw new Error('no sideways scroller around the node');
}

const styles: MarkdownStyles = StyleSheet.create({
  body: { color: '#b0d1e5', fontSize: 15, lineHeight: 22 }, quoteText: { color: '#b0d1e6' }, strong: { fontWeight: '600' }, em: { fontStyle: 'italic' }, strike: {}, link: { color: '#00aaff' }, muted: {},
  heading: { color: '#ffffff' }, h1: { fontSize: 24 }, h2: { fontSize: 21 }, h3: { fontSize: 19 }, h4: {}, h5: {}, h6: {},
  quote: { borderLeftWidth: 3 }, item: { marginLeft: 20 }, marker: { position: 'absolute' }, dot: {}, number: {}, box: {}, boxDone: {}, rule: {},
  table: { borderWidth: 1 }, tableRow: { flexDirection: 'row' }, tableRule: {}, cell: { color: '#c0ffee', fontSize: 13.5, paddingHorizontal: 10 }, headCell: { fontWeight: '600' }, center: {}, right: {},
});
const pill = (fontSize: number): MarkdownPill => ({ ...StyleSheet.create({ box: { paddingHorizontal: 6, backgroundColor: '#123456' }, text: { fontFamily: 'TestMono', fontSize } }), fontSize, padH: 6, icon: 14 });
const pills = { body: pill(13), cell: pill(11), h1: pill(19), h2: pill(17), h3: pill(15), h4: pill(14), h5: pill(14), h6: pill(13) };
function CodeBlock({ code, highlighted }: MarkdownCodeBlockProps) {
  return <View testID="code-block">{codeScroll({ code, highlighted, look: { scroll: {}, text: { fontFamily: 'TestMono' }, highlight: { k: { color: '#ff0001' }, s: {}, n: {}, c: {}, f: {}, t: {} } }, kit: { text: { selectable: false }, longPress } })}</View>;
}
const longPress = jest.fn();
const kit: MarkdownKit = {
  styles, pills, monoAdvance: 0.6,
  list: { indent: 20, line: 22, dot: 6, dotCenter: 13, box: 16 }, quoteInset: 13,
  cell: { size: 13.5, pad: 10, font: SYSTEM_FONT },
  text: { selectable: false }, longPress, check: <Text>✓</Text>,
  fileIcon: name => <Text>icon:{name}</Text>, CodeBlock,
};
/** The width beside the text on a 375 pt phone with Minicode's widest inset. */
const ROOM = 313;
async function draw(text: string, overrides: Partial<MarkdownKit> = {}) {
  const segments = splitReply(text, false);
  await render(<View>{segments.map(segment => <View key={segment.id}>{segment.kind === 'code'
    ? <CodeBlock lang={segment.lang ?? ''} code={segment.code ?? ''} />
    : markdownBlocks(segment, { ...kit, ...overrides }, { gap: 0, room: ROOM, scale: 1, bleed: 16 })}</View>)}</View>);
}
const rows = () => screen.getAllByTestId('table-row').map(row => (row as unknown as Host).children as Host[]);
afterEach(() => longPress.mockReset());

// Defect: a table wider than the text wraps or clips instead of scrolling sideways, or a table that fits sits in a scroller anyway.
test('a wide table scrolls sideways out to the page edges; one that fits does not', async () => {
  await draw('| a | b |\n| - | - |\n| 1 | 2 |');
  expect(screen.getByTestId('table')).toBeOnTheScreen();
  expect(screen.queryByTestId('table-scroll')).not.toBeOnTheScreen();
  const prose = 'a sentence long enough that it has to wrap onto several lines';
  await draw(`| One | Two | Three | Four |\n| - | - | - | - |\n| ${prose} | ${prose} | ${prose} | ${prose} |`);
  const scroll = screen.getByTestId('table-scroll');
  expect(scroll.props.horizontal).toBe(true);
  expect(style(scroll)).toMatchObject({ marginHorizontal: -16 });
  expect(rows()[0]!.reduce((total, cell) => total + Number(style(cell).width), 0)).toBeGreaterThan(ROOM);
  const cell = within(scroll).getAllByText(prose)[0]!;
  expect(claimedInsideScroller(cell as unknown as Host)).toBe(true);
  await fireEvent(cell, 'longPress');
  expect(longPress).toHaveBeenCalledTimes(1);
});

// Defect: column widths ignore their content, so a long column is as narrow as a short one, or rows size their own cells and columns drift apart.
test('each column is as wide as its content, the same in every row', async () => {
  await draw('| Id | Description |\n| - | - |\n| 1 | a much longer description |\n| 22 | short |');
  const table = rows();
  for (const column of [0, 1]) expect(new Set(table.map(row => style(row[column]!).flexBasis)).size).toBe(1);
  const [id, description] = table[0]!.map(cell => Number(style(cell).flexBasis));
  expect(description).toBeGreaterThan(2 * id!);
});

// Defect (owner report 2026-10-31): tapping a file an agent named does nothing, or inline code that names no file looks tappable.
test('every file reference opens, a binary one included; other inline code stays a pill', async () => {
  const onFile = jest.fn();
  await draw('Open `docs/report.md` or `archive.pdf`, then run `pnpm test`.', { onFile });
  await fireEvent.press(screen.getByRole('button', { name: 'Open docs/report.md' }));
  await fireEvent.press(screen.getByRole('button', { name: 'Open archive.pdf' }));
  expect(onFile.mock.calls).toEqual([['docs/report.md'], ['archive.pdf']]);
  expect(screen.getAllByRole('button')).toHaveLength(2);
  expect(screen.getAllByTestId('inline-code')).toHaveLength(3);
});

// Defect (owner's screenshot 2026-10-31): a scroller gives its rows no width and Yoga then ignores a flex basis, so each
// row sizes its cells to their text and a wide table's columns don't line up.
test('a wide table fixes each column to one width in every row', async () => {
  const prose = 'a sentence long enough that it has to wrap onto several lines';
  await draw(`| One | Two | Three | Four |\n| - | - | - | - |\n| ${prose} | short | ${prose} | ${prose} |\n| 1 | ${prose} | 3 | 4 |`);
  const table = rows();
  for (const column of [0, 1, 2, 3]) {
    expect(new Set(table.map(row => style(row[column]!).width)).size).toBe(1);
    expect(style(table[0]![column]!).flexBasis).toBeUndefined();
  }
});

// Defect: a long code line wraps, or the message around it takes the touch, so iOS will not scroll it into view.
test('a code block scrolls a long line sideways and keeps the message long press', async () => {
  await draw('```ts\nconst answer = compute(42); // a line much longer than the phone is wide, which must not wrap\n```');
  const code = screen.getByText(/a line much longer/);
  expect(claimedInsideScroller(code as unknown as Host)).toBe(true);
  let text: Host | null = code as unknown as Host;
  for (; text; text = text.parent) expect(text.props.numberOfLines).toBeUndefined();
  await fireEvent(code, 'longPress');
  expect(longPress).toHaveBeenCalledTimes(1);
});

// Defect: the walk draws with its own look and ignores the app's injected styles, pills, icons or marks.
test('body, heading, cell, inline code and task styles come from the injected kit', async () => {
  await draw('## Title\n\nRun `npm test` in `src/App.tsx`.\n\n- [x] done\n\n| h |\n| - |\n| cell |');
  // Each run of text sits in its block's Text, which carries the block's style.
  expect(style(screen.getByText('Title').parent!)).toMatchObject({ color: '#ffffff', fontSize: 21 });
  expect(style(screen.getByText('Run ').parent!)).toMatchObject({ color: '#b0d1e5', fontSize: 15 });
  const [code, file] = screen.getAllByTestId('inline-code');
  expect(style(code!)).toMatchObject({ backgroundColor: '#123456', paddingHorizontal: 6 });
  expect(style(within(code!).getByText('npm test'))).toMatchObject({ fontFamily: 'TestMono', fontSize: 13 });
  expect(within(file!).getByText('icon:src/App.tsx')).toBeOnTheScreen();
  expect(screen.getByRole('checkbox')).toHaveTextContent('✓');
  expect(style(screen.getByText('cell').parent!)).toMatchObject({ color: '#c0ffee' });
});

// Defects: an app's image view ignored for a paragraph that is only an image, or an image the app declines left blank instead of its placeholder.
test('a lone image paragraph is the app\'s view of it, else its placeholder text', async () => {
  const image = jest.fn(({ src }: { src: string; alt: string }) => src.startsWith('blob:') ? <Text>drawn {src}</Text> : undefined);
  await draw('![chart](blob:abc)\n\n![remote](https://example.invalid/a.png)', { image });
  expect(screen.getByText('drawn blob:abc')).toBeOnTheScreen();
  expect(screen.getByText('[Image: remote]')).toBeOnTheScreen();
  expect(image).toHaveBeenCalledWith({ src: 'blob:abc', alt: 'chart' });
});

// Defects: an app without alerts loses the marker text it would show in a quote; an app with them shows the marker or misses the kind.
test('an alert is a quote unless the app draws alerts, which get the kind and the body without its marker', async () => {
  await draw('> [!WARNING]\n> Mind the **gap**.');
  expect(screen.getByText(/^\[!WARNING\]/)).toBeOnTheScreen();
  const Frame = ({ kind, children }: MarkdownAlertProps) => <View testID={`alert-${kind}`}>{children}</View>;
  await draw('> [!warning]\n> Mind the **gap**.', { alert: { inset: 26, Frame } });
  expect(within(screen.getByTestId('alert-warning')).getByText('Mind the gap.')).toBeOnTheScreen();
  expect(screen.queryByText(/\[!/)).not.toBeOnTheScreen();
});

test('an injected text view keeps the app\'s own VoiceOver action beside each link\'s Open action', async () => {
  const own = jest.fn(), open = jest.spyOn(Linking, 'openURL').mockResolvedValue(true);
  const TextView = (props: TextProps) => <Text {...props} />;
  await draw('See [the docs](https://example.com/docs) first.', { Text: TextView, text: { accessibilityActions: [{ name: 'menu', label: 'Message actions' }], onAccessibilityAction: own } });
  const paragraph = screen.getByText(/^See /);
  expect(paragraph.props.accessibilityActions).toEqual([{ name: 'menu', label: 'Message actions' }, { name: 'open-link-0', label: 'Open the docs' }]);
  await fireEvent(paragraph, 'accessibilityAction', { nativeEvent: { actionName: 'menu' } });
  await fireEvent(paragraph, 'accessibilityAction', { nativeEvent: { actionName: 'open-link-0' } });
  expect(own).toHaveBeenCalledTimes(1);
  expect(open).toHaveBeenCalledWith('https://example.com/docs');
  open.mockRestore();
});

test('an authored feed file link resolves against the checkout and never opens a browser', async () => {
  const onFile = jest.fn(), browser = jest.spyOn(Linking, 'openURL').mockResolvedValue(true);
  const [segment] = splitReply('Open [source file](src/report.md#L4).', false);
  try {
    await render(<FeedLinksProvider active={false} call={jest.fn()} env="remote" cwd="/synthetic" fileCwd="/synthetic/checkout"
      colors={{ ink: '#000000', surface: '#ffffff', open: '#107444', merged: '#5e3587', closed: '#991b1b', draft: '#686868', running: '#373737' }}>
      {markdownBlocks(segment, { ...kit, onFile, feedLinkCwd: '/synthetic/checkout', feedLinkInk: '#000000' }, { gap: 0, room: ROOM, scale: 1, bleed: 16 })}
    </FeedLinksProvider>);
    expect(screen.getByTestId('website-mark-file', { includeHiddenElements: true })).toBeOnTheScreen();
    await fireEvent.press(screen.getByRole('link', { name: 'source file' }));
    expect(onFile).toHaveBeenCalledWith('/synthetic/checkout/src/report.md', { line: 4 });
    expect(browser).not.toHaveBeenCalled();
  } finally { browser.mockRestore(); }
});

test('local video, archive, home and spaced paths in prose, inline code and links route to onFile with line locations', async () => {
  const onFile = jest.fn();
  const text = [
    'Saved clip at /Users/me/Movies/demo.mp4 and /Users/me/My\\ Videos/clip.mov.',
    'Check `docs/My Guide.md:12` and `~/Downloads/installer.dmg`, then run `pnpm test`.',
    'Open [report](~/Notes/summary.html#L7).',
  ].join('\n\n');
  const segments = splitReply(text, false);
  await render(<View>{segments.map(segment => <View key={segment.id}>{markdownBlocks(segment, { ...kit, onFile, feedLinkCwd: '/srv/app' }, { gap: 0, room: ROOM, scale: 1, bleed: 16 })}</View>)}</View>);
  await fireEvent.press(screen.getByRole('button', { name: 'Open /Users/me/Movies/demo.mp4' }));
  await fireEvent.press(screen.getByRole('button', { name: 'Open /Users/me/My Videos/clip.mov' }));
  await fireEvent.press(screen.getByRole('button', { name: 'Open docs/My Guide.md' }));
  await fireEvent.press(screen.getByRole('button', { name: 'Open ~/Downloads/installer.dmg' }));
  await fireEvent.press(screen.getByRole('link', { name: 'report' }));
  expect(onFile.mock.calls).toEqual([
    ['/Users/me/Movies/demo.mp4'],
    ['/Users/me/My Videos/clip.mov'],
    ['docs/My Guide.md', { line: 12 }],
    ['~/Downloads/installer.dmg'],
    ['~/Notes/summary.html', { line: 7 }],
  ]);
});

test('dotted code identifiers stay plain pills while path-qualified and unmistakable file names stay tappable', async () => {
  const onFile = jest.fn();
  await draw(
    'Check `self.db`, `ctx.db`, `req.app`, `foo.so`, `x.img`, `process.env`, `console.log` vs `./data.db`, `/Applications/Minicode.app`, `lib/foo.so`, `assets/disk.img`, `installer.dmg`.',
    { onFile },
  );
  expect(screen.queryByRole('button', { name: 'Open self.db' })).not.toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Open ctx.db' })).not.toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Open req.app' })).not.toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Open foo.so' })).not.toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Open x.img' })).not.toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Open process.env' })).not.toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Open console.log' })).not.toBeOnTheScreen();
  for (const target of ['./data.db', '/Applications/Minicode.app', 'lib/foo.so', 'assets/disk.img', 'installer.dmg']) {
    await fireEvent.press(screen.getByRole('button', { name: `Open ${target}` }));
  }
  expect(onFile.mock.calls).toEqual([
    ['./data.db'],
    ['/Applications/Minicode.app'],
    ['lib/foo.so'],
    ['assets/disk.img'],
    ['installer.dmg'],
  ]);
});
