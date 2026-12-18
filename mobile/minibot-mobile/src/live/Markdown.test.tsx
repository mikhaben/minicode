import { Linking, StyleSheet, type StyleProp, type TextStyle, type ViewStyle } from 'react-native';
import { act, fireEvent, render, within } from '@testing-library/react-native';
import * as Clipboard from 'expo-clipboard';
import type { TestInstance } from 'test-renderer';
import { colors } from '../theme/tokens';
import { Icon } from '../ui/Icon';
import { Markdown } from './Markdown';

/** Plan 2026-10-26-minibot-polish, task 2.4: the reply every renderer must show as markdown. */
const REPLY = [
  '## Summary', '',
  'The **sidebar** keeps *focus* and `count` in view.', '',
  '- one', '  - nested', '- two', '',
  '```ts', 'const answer = compute(42);', '```', '',
  '| a | b | c |', '| - | - | - |', '| 1 | 2 | 3 |', '',
  'See [the docs](https://example.com/docs) and /Users/x/a.md.',
].join('\n');
const flat = (node: { props: { style?: unknown } }) => StyleSheet.flatten(node.props.style as StyleProp<ViewStyle & TextStyle>) ?? {};
type Host = { props: Record<string, unknown>; parent: Host | null; children: unknown[] };
/** Whether a touch on `node` is claimed inside the sideways scroller around it; iOS will not scroll one whose touch the message around it holds. */
function claimedInsideScroller(node: Host): boolean {
  let claimed = false;
  for (let current: Host | null = node; current; current = current.parent) {
    if (current.props.horizontal) return claimed;
    if (current.props.onStartShouldSetResponder) claimed = true;
  }
  throw new Error('no sideways scroller around the node');
}
afterEach(() => { jest.useRealTimers(); jest.restoreAllMocks(); jest.mocked(Clipboard.setStringAsync).mockReset().mockResolvedValue(true); });

// Defects (R4): the reply renders as plain text, a link does not open, or a file path stays prose.
test('renders headings, nested lists, emphasis, code, tables, links and file chips', async () => {
  const open = jest.spyOn(Linking, 'openURL').mockResolvedValue(true);
  const view = await render(<Markdown text={REPLY} streaming={false} />);
  expect(view.getByRole('header')).toHaveTextContent('Summary');
  // Each run of text sits in the Text of its emphasis.
  expect(flat(view.getByText('sidebar').parent!)).toMatchObject({ fontFamily: 'Inter-SemiBold' });
  expect(flat(view.getByText('focus').parent!)).toMatchObject({ fontStyle: 'italic' });
  expect(flat(view.getByText('count'))).toMatchObject({ fontFamily: 'IBMPlexMono-Regular' });
  expect(view.getByText('nested')).toBeOnTheScreen();
  expect(view.getByText('const', { exact: false })).toBeOnTheScreen();
  expect(view.queryByText(/```/)).not.toBeOnTheScreen();
  expect(['a', 'b', 'c', '1', '2', '3'].map(cell => view.getByText(cell))).toHaveLength(6);
  const file = view.getAllByTestId('inline-code').find(pill => within(pill).queryByText('/Users/x/a.md'))!;
  expect(file.queryAll(node => node.type === 'RNSVGSvgView')).toHaveLength(1);
  await fireEvent.press(view.getByRole('link'));
  expect(open).toHaveBeenCalledWith('https://example.com/docs');
  open.mockRestore();
});

test('reply text in a message renders as selectable native text views, and a long press opens no menu', async () => {
  const menu = jest.fn();
  const view = await render(<Markdown text={'Run `git status` first.\n\n## Then\n\n- `pnpm test` passes'} streaming={false} onMenu={menu} />);
  for (const text of [/^Run /, 'Then', /passes$/]) {
    expect(view.getByText(text).props).toMatchObject({ selectable: true, uiTextView: true });
    await fireEvent(view.getByText(text), 'longPress');
  }
  expect(menu).not.toHaveBeenCalled();
});

test('inline code in a message is a monospace span of its text tinted like the pill, so a copy holds the code', async () => {
  const view = await render(<Markdown text={'Run `git status` in `src/main.ts` first.'} streaming={false} onMenu={() => {}} />);
  const paragraph = view.getByText(/^Run /);
  expect(paragraph).toHaveTextContent('Run git status in src/main.ts first.', { exact: true });
  expect(within(paragraph).queryAllByTestId('inline-code').map(code => code.type)).toEqual(['RCTText', 'RCTText']);
  expect(flat(view.getByText('git status'))).toMatchObject({ fontFamily: 'IBMPlexMono-Regular', fontSize: 12.5, color: colors.ink, backgroundColor: colors.sunk });
});

test('VoiceOver offers Message actions on message text beside a link\'s Open action', async () => {
  const menu = jest.fn(), open = jest.spyOn(Linking, 'openURL').mockResolvedValue(true);
  const view = await render(<Markdown text={'See [the docs](https://example.com/docs) first.'} streaming={false} onMenu={menu} />);
  const paragraph = view.getByText(/^See /);
  expect(paragraph.props.accessibilityActions).toEqual([{ name: 'menu', label: 'Message actions' }, { name: 'open-link-0', label: 'Open the docs' }]);
  await fireEvent(paragraph, 'accessibilityAction', { nativeEvent: { actionName: 'menu' } });
  expect(menu).toHaveBeenCalledTimes(1);
  await fireEvent(paragraph, 'accessibilityAction', { nativeEvent: { actionName: 'open-link-0' } });
  expect(open).toHaveBeenCalledWith('https://example.com/docs');
});

// Defect: a fence still streaming shows its backticks as text until it closes.
test('renders a half-streamed fence as code', async () => {
  const view = await render(<Markdown text={'Working on it:\n\n```ts\nconst a = 1;'} streaming onMenu={() => {}} />);
  expect(flat(view.getByText('const a = 1;').parent!)).toMatchObject({ fontFamily: 'IBMPlexMono-Regular' });
  expect(view.queryByText(/```/)).not.toBeOnTheScreen();
});

// Owner (f): tables scroll sideways as in Minicode iOS. Defects: a row's cells sized by their own
// text, so columns drift apart; a column as narrow as its neighbour whatever it holds; a table wider
// than the text that wraps or clips instead of scrolling; a scroller whose touch the message holds.
test('a table gives each column its content width in every row, and scrolls sideways only when it cannot fit', async () => {
  const menu = jest.fn();
  const view = await render(<Markdown text={'| Id | Description |\n| - | - |\n| 1 | a much longer description |\n| 22 | short |'} streaming={false} onMenu={menu} />);
  const rows = () => view.getAllByTestId('table-row').map(row => (row as unknown as Host).children as Host[]);
  for (const column of [0, 1]) expect(new Set(rows().map(row => flat(row[column]!).flexBasis)).size).toBe(1);
  expect(Number(flat(rows()[0]![1]!).flexBasis)).toBeGreaterThan(2 * Number(flat(rows()[0]![0]!).flexBasis));
  expect(view.queryByTestId('table-scroll')).not.toBeOnTheScreen();

  const prose = 'a sentence long enough that it has to wrap onto several lines';
  await view.rerender(<Markdown text={`| One | Two | Three | Four |\n| - | - | - | - |\n| ${prose} | ${prose} | ${prose} | ${prose} |`} streaming={false} onMenu={menu} />);
  const scroll = view.getByTestId('table-scroll');
  expect(scroll.props.horizontal).toBe(true);
  expect(flat(scroll)).toMatchObject({ marginHorizontal: -16 });
  const cell = within(scroll).getAllByText(prose)[0]!;
  expect(claimedInsideScroller(cell as unknown as Host)).toBe(true);
  await fireEvent(cell, 'longPress');
  expect(menu).not.toHaveBeenCalled();
});

// Owner (f): a long code line scrolls instead of wrapping. Defects: the line wraps, or the message holds the touch so iOS will not scroll it.
test('a long code line scrolls sideways, and a long press on it opens no menu', async () => {
  const menu = jest.fn();
  const view = await render(<Markdown text={'```ts\nconst answer = compute(42); // a line much longer than the phone is wide\n```'} streaming={false} onMenu={menu} />);
  const line = view.getByText(/a line much longer/);
  expect(claimedInsideScroller(line as unknown as Host)).toBe(true);
  for (let node: Host | null = line as unknown as Host; node; node = node.parent) expect(node.props.numberOfLines).toBeUndefined();
  await fireEvent(line, 'longPress');
  expect(menu).not.toHaveBeenCalled();
});

// Owner (g): inline code in Night's look. Defects: Minicode's colors or Menlo, or a flat nested Text run iOS draws without padding or radius.
test('outside a message, text is not selectable and inline code is a padded, rounded pill in Night\'s mono and colors', async () => {
  const view = await render(<Markdown text={'Run `git status` first.'} streaming={false} />);
  expect(view.getByText(/^Run /).props.selectable).toBe(false);
  const pill = view.getByTestId('inline-code');
  expect(flat(pill)).toMatchObject({ paddingHorizontal: 6, paddingVertical: 2, borderRadius: 6, backgroundColor: colors.sunk });
  expect(flat(within(pill).getByText('git status'))).toMatchObject({ fontFamily: 'IBMPlexMono-Regular', fontSize: 12.5, color: colors.ink });
});

test.each([false, true])('copies fenced code with its language and restarts 1500 ms feedback (streaming=%s)', async streaming => {
  jest.useFakeTimers();
  const write = jest.mocked(Clipboard.setStringAsync).mockResolvedValue(true);
  const view = await render(<Markdown text={'```ts\nconst answer = 42;\n  next();' + (streaming ? '' : '\n```')} streaming={streaming} onMenu={() => {}} />);
  const button = view.getByRole('button', { name: 'Copy code' });
  expect(button).toHaveTextContent('ts');
  expect(flat(button)).toMatchObject({ borderRadius: 999, minHeight: 44 });
  expect(button.queryAll(node => node.type === 'RNSVGRect')).toHaveLength(1);
  await fireEvent.press(button);
  expect(write).toHaveBeenCalledWith('const answer = 42;\n  next();');
  expect(view.getByRole('button', { name: 'Copied' })).toHaveTextContent('Copied');
  expect(button.queryAll(node => node.props.d === 'M20 6 9 17l-5-5')).toHaveLength(1);
  await act(() => jest.advanceTimersByTime(1000));
  await fireEvent.press(view.getByRole('button', { name: 'Copied' }));
  await act(() => jest.advanceTimersByTime(1499));
  expect(view.getByRole('button', { name: 'Copied' })).toHaveTextContent('Copied');
  await act(() => jest.advanceTimersByTime(1));
  expect(view.getByRole('button', { name: 'Copy code' })).toHaveTextContent('ts');
  expect(write).toHaveBeenCalledTimes(2);
});

test('uses Copy without a language and reports a rejected write for 1500 ms in a nested fence', async () => {
  jest.useFakeTimers();
  const write = jest.mocked(Clipboard.setStringAsync).mockRejectedValueOnce(new Error('Denied'));
  const view = await render(<Markdown text={'> ```\n> plain code\n> ```'} streaming={false} onMenu={() => {}} />);
  expect(view.getByRole('button', { name: 'Copy code' })).toHaveTextContent('Copy');
  let code = view.getByText('plain code');
  while (code.parent && code.props.selectable === undefined) code = code.parent;
  expect(code.props.selectable).toBe(true);
  expect(code.props.uiTextView).toBeUndefined();
  await fireEvent.press(view.getByRole('button', { name: 'Copy code' }));
  expect(write).toHaveBeenCalledWith('plain code');
  expect(view.getByRole('button', { name: 'Copy failed' })).toHaveTextContent('Copy failed');
  await act(() => jest.advanceTimersByTime(1499));
  expect(view.getByRole('button', { name: 'Copy failed' })).toBeOnTheScreen();
  await act(() => jest.advanceTimersByTime(1));
  expect(view.getByRole('button', { name: 'Copy code' })).toHaveTextContent('Copy');
});

test('reports a write the clipboard declines', async () => {
  jest.mocked(Clipboard.setStringAsync).mockResolvedValueOnce(false);
  const view = await render(<Markdown text={'```sh\nls\n```'} streaming={false} onMenu={() => {}} />);
  await fireEvent.press(view.getByRole('button', { name: 'Copy code' }));
  expect(view.getByRole('button', { name: 'Copy failed' })).toHaveTextContent('Copy failed');
});

test('clears copy feedback on unmount and ignores a late clipboard completion', async () => {
  jest.useFakeTimers();
  let finish!: (value: boolean) => void;
  jest.mocked(Clipboard.setStringAsync).mockResolvedValueOnce(true).mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
  const view = await render(<Markdown text={'```ts\ncode\n```'} streaming={false} onMenu={() => {}} />);
  await fireEvent.press(view.getByRole('button', { name: 'Copy code' }));
  expect(view.getByRole('button', { name: 'Copied' })).toBeOnTheScreen();
  const clear = jest.spyOn(globalThis, 'clearTimeout');
  await fireEvent.press(view.getByRole('button', { name: 'Copied' }));
  await view.unmount();
  expect(clear).toHaveBeenCalled();
  const schedule = jest.spyOn(globalThis, 'setTimeout');
  await act(async () => { finish(true); });
  expect(schedule).not.toHaveBeenCalled();
});

test.each(['NOTE', 'TIP', 'IMPORTANT', 'WARNING', 'CAUTION'])('renders a case-insensitive %s callout with a title and rich body', async kind => {
  const view = await render(<Markdown text={`> [!${kind.toLowerCase()}]\n> A **useful** callout.\n>\n> Another paragraph.`} streaming={false} />);
  expect(view.getByText(kind[0] + kind.slice(1).toLowerCase())).toBeOnTheScreen();
  expect(view.getByText('A useful callout.')).toBeOnTheScreen();
  expect(flat(view.getByText('useful').parent!)).toMatchObject({ fontFamily: 'Inter-SemiBold' });
  expect(view.getByText('Another paragraph.')).toBeOnTheScreen();
  expect(view.queryByText(/\[!/)).not.toBeOnTheScreen();
});

test('preserves unknown markers and recognizes an alert nested inside a plain quote', async () => {
  const view = await render(<Markdown text={'> [!FOO]\n> Unknown quote.\n\n> Outer quote.\n>\n> > [!NOTE] A nested callout.'} streaming={false} onMenu={() => {}} />);
  expect(view.getByText('[!FOO] Unknown quote.')).toBeOnTheScreen();
  expect(view.getByText('Outer quote.')).toBeOnTheScreen();
  expect(view.getByText('Note')).toBeOnTheScreen();
  expect(view.getByText('A nested callout.')).toBeOnTheScreen();
});

test.each([false, true])('renders read-only app task checkboxes in mixed and nested lists (streaming=%s)', async streaming => {
  const view = await render(<Markdown text={'- [x] **Done** task\n- Ordinary item\n  - [ ] Nested task\n\n3. [X] Ordered task\n4. Ordinary ordered item'} streaming={streaming} onMenu={() => {}} />);
  const boxes = view.getAllByRole('checkbox');
  expect(boxes.map(box => box.props.accessibilityState)).toEqual([{ checked: true, disabled: true }, { checked: false, disabled: true }, { checked: true, disabled: true }]);
  expect(flat(boxes[0])).toMatchObject({ backgroundColor: '#3EF0B1', borderRadius: 4 });
  expect(flat(boxes[1])).toMatchObject({ borderColor: 'rgba(255, 255, 255, .13)' });
  expect(boxes[0].queryAll(node => node.props.d === 'M20 6 9 17l-5-5')).toHaveLength(1);
  expect(boxes[1].queryAll(node => node.props.d === 'M20 6 9 17l-5-5')).toHaveLength(0);
  expect(view.getByText('Done task')).toBeOnTheScreen();
  expect(view.getByText('Nested task')).toBeOnTheScreen();
  expect(view.getByText('Ordered task')).toBeOnTheScreen();
  expect(view.getByText('Ordinary item')).toBeOnTheScreen();
  expect(view.getByText('4.')).toBeOnTheScreen();
  expect(view.queryByText(/\[[ xX]\]/)).not.toBeOnTheScreen();
  expect(boxes.every(box => box.props.onPress === undefined)).toBe(true);
});

test('Note draws the information icon rather than a question mark', async () => {
  const shapes = (node: TestInstance) => node.queryAll(child => typeof child.type === 'string' && child.type.startsWith('RNSVG') && !['RNSVGSvgView', 'RNSVGGroup'].includes(child.type))
    .map(child => JSON.stringify([child.type, child.props.d, child.props.cx, child.props.cy, child.props.r]));
  const information = shapes((await render(<Icon name="info" />)).root!);
  const question = shapes((await render(<Icon name="circle-help" />)).root!);
  expect(information).not.toHaveLength(0);
  expect(information).not.toEqual(question);
  const view = await render(<Markdown text={'> [!NOTE]\n> Information.'} streaming={false} onMenu={() => {}} />);
  expect(shapes(view.getByRole('header', { name: 'Note' }).parent!)).toEqual(information);
});
