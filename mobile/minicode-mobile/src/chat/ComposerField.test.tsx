import { act, fireEvent, render, screen } from '@testing-library/react-native';
import { Dimensions, processColor, StyleSheet, type ViewStyle } from 'react-native';
import { ACCENT_PRESETS, deriveTheme, DEFAULT_APPEARANCE } from '@minicode/theme';
import { composerRows } from '../testing/chat';
import { MotionProvider } from '../motion/MotionProvider';
import { AppearanceTheme } from '../theme/ThemeProvider';
import { ComposerField } from './ComposerField';

const dimensions = { window: Dimensions.get('window'), screen: Dimensions.get('screen') };
afterEach(() => { Dimensions.set(dimensions); });

const field = (text: string, attached = false) => <ComposerField text={text} attached={attached} placeholder="Ask" editable mode="send" sendDisabled={false} attachDisabled={false}
  onChangeText={() => {}} onSelectionChange={() => {}} onAttach={() => {}} onSend={() => {}} />;

test('the input grows and shrinks a line at a time with the measured draft, between one and six lines', async () => {
  const viewport = { width: 375, height: 812, scale: 3, fontScale: 1 };
  Dimensions.set({ window: viewport, screen: viewport });
  const view = await render(field(''));
  let draft = '';
  const height = () => StyleSheet.flatten(screen.getByTestId('composer-input').props.style).height;
  // The library mock reads a shared value only when the component renders, so each measurement re-renders.
  const measure = async (lines: number) => {
    await act(async () => { fireEvent(screen.getByTestId('composer-measure', { includeHiddenElements: true }), 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 280, height: 16 + 22 * lines } } }); });
    await view.rerender(field(draft));
  };
  await measure(1);
  expect(height()).toBe(38);
  draft = 'First\n';
  await view.rerender(field(draft));
  await measure(2);
  expect(height()).toBe(60);
  await measure(9);
  expect(height()).toBe(148);
  draft = '';
  await view.rerender(field(draft));
  await measure(1);
  expect(height()).toBe(38);
});

test('a pasted draft that wraps to several lines takes its height at once, and a shorter draft still eases down', async () => {
  const viewport = { width: 375, height: 812, scale: 3, fontScale: 1 };
  Dimensions.set({ window: viewport, screen: viewport });
  const flights = jest.spyOn(jest.requireMock<typeof import('react-native-reanimated')>('react-native-reanimated'), 'withTiming').mockImplementation(target => target);
  try {
    const link = `https://example.test/${'segment/'.repeat(30)}`;
    const view = await render(field(''));
    const layout = async (draft: string, lines: number) => {
      await view.rerender(field(draft));
      await act(async () => { fireEvent(screen.getByTestId('composer-measure', { includeHiddenElements: true }), 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 341, height: 16 + 22 * lines } } }); });
      await view.rerender(field(draft));
    };
    const height = () => StyleSheet.flatten(screen.getByTestId('composer-input').props.style).height;
    await layout('', 1);
    await layout(link, 5);
    expect(height()).toBe(126);
    expect(flights).not.toHaveBeenCalledWith(126, expect.anything(), expect.any(Function));
    await layout('Short', 1);
    expect(flights).toHaveBeenCalledWith(38, expect.anything(), expect.any(Function));
    expect(height()).toBe(126);
  } finally { flights.mockRestore(); }
});

test('a completed shrink cannot override a newer input measurement', async () => {
  const viewport = { width: 375, height: 812, scale: 3, fontScale: 1 };
  Dimensions.set({ window: viewport, screen: viewport });
  const reanimated = jest.requireMock<typeof import('react-native-reanimated')>('react-native-reanimated');
  const flights = jest.spyOn(reanimated, 'withTiming').mockImplementation(height => height);
  try {
    const view = await render(field('Long draft'));
    const measure = async (text: string, height: number) => {
      await view.rerender(field(text));
      await act(async () => { fireEvent(screen.getByTestId('composer-measure', { includeHiddenElements: true }), 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 280, height } } }); });
    };
    await measure('Long draft', 104);
    await measure('', 38);
    const finishShrink = flights.mock.calls.findLast(([height, , complete]) => height === 38 && complete)?.[2];
    expect(finishShrink).toBeDefined();
    await measure('A new, longer draft', 126);
    await act(async () => { finishShrink?.(true); });
    expect(screen.getByTestId('composer-input')).toHaveStyle({ height: 126 });
  } finally { flights.mockRestore(); }
});

// Reanimated 4.5 can lose a settled animated style, so a height kept only there collapses on the
// next render. Defect: the resting height left to the animated style instead of the view's own.
test('the height at rest is in the view\'s own style', async () => {
  const view = await render(field('a\nb'));
  await act(async () => { fireEvent(screen.getByTestId('composer-measure', { includeHiddenElements: true }), 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 280, height: 60 } } }); });
  await act(async () => { fireEvent(screen.getByTestId('composer-measure', { includeHiddenElements: true }), 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 280, height: 104 } } }); });
  await view.rerender(field('a\nb'));
  const own = (screen.getByTestId('composer-input').props.style as ViewStyle[]).filter(style => !('viewDescriptors' in style));
  expect(StyleSheet.flatten(own).height).toBe(104);
});

// Owner, 2026-10-13 (composer refs 29 and 30). Defects: an empty composer opening its second row
// on focus; typed text left squeezed between + and Send; the + and Send row drawn over the text
// instead of under it; the input mounted anew in its row, which drops the keyboard on the first
// keystroke; the hidden copy measuring lines at a width the text does not wrap at; or a cleared
// draft keeping the two rows.
test('an empty field is one calm row; text moves the input to its own full-width row above + and Send; clearing it returns', async () => {
  const view = await render(field(''));
  expect(composerRows()).toBe('one row');
  const message = screen.getByLabelText('Message');
  await fireEvent(message, 'focus');
  expect(composerRows()).toBe('one row');
  await view.rerender(field('G'));
  expect(composerRows()).toBe('two rows');
  expect(screen.getByLabelText('Message')).toBe(message);
  const input = StyleSheet.flatten(screen.getByTestId('composer-input').props.style);
  const copy = StyleSheet.flatten(screen.getByTestId('composer-measure', { includeHiddenElements: true }).props.style);
  const padding = StyleSheet.flatten(screen.getByTestId('composer-field').props.style).padding;
  expect([copy.left, copy.right]).toEqual([Number(padding) + Number(input.marginLeft), Number(padding) + Number(input.marginRight)]);
  await view.rerender(field('Generate me an image of a snowman,\nthen a second line'));
  expect(composerRows()).toBe('two rows');
  await view.rerender(field(''));
  expect(composerRows()).toBe('one row');
  expect(screen.getByLabelText('Message')).toBe(message);
  await view.rerender(field('', true));
  expect(composerRows()).toBe('two rows');
});

test('the Undo send ring is drawn in the button\'s icon ink, so it reads on the lit button with any accent', async () => {
  for (const accent of [null, ...ACCENT_PRESETS.map((preset) => preset.color)]) {
    const appearance = { ...DEFAULT_APPEARANCE, accent };
    const theme = deriveTheme(appearance);
    const view = await render(<AppearanceTheme appearance={appearance}><MotionProvider><ComposerField text="" attached={false} placeholder="Ask" editable mode="undo" sendDisabled={false} attachDisabled={false}
      deadlineAt={Date.now() + 2500} onChangeText={() => {}} onSelectionChange={() => {}} onAttach={() => {}} onSend={() => {}} /></MotionProvider></AppearanceTheme>);
    const button = screen.getByRole('button', { name: 'Undo send' });
    expect(StyleSheet.flatten(button.props.style)).toMatchObject({ backgroundColor: theme.accent });
    const ring = screen.getByTestId('undo-send-border', { includeHiddenElements: true });
    const strokes: unknown[] = [];
    const walk = (node: typeof ring) => { if (node.props.stroke !== undefined) strokes.push(node.props.stroke); for (const child of node.children) if (typeof child !== 'string') walk(child); };
    walk(ring);
    expect(strokes.length).toBeGreaterThan(0);
    expect(new Set(strokes)).toEqual(new Set([{ type: 0, payload: processColor(theme.onAccent) }]));
    expect(theme.onAccent).not.toBe(theme.accent);
    await view.unmount();
  }
});

test('the Undo send ring starts at twelve o\'clock and runs clockwise once round the button', async () => {
  await render(<MotionProvider><ComposerField text="" attached={false} placeholder="Ask" editable mode="undo" sendDisabled={false} attachDisabled={false}
    deadlineAt={Date.now() + 2500} onChangeText={() => {}} onSelectionChange={() => {}} onAttach={() => {}} onSend={() => {}} /></MotionProvider>);
  const ring = screen.getByTestId('undo-send-border', { includeHiddenElements: true });
  const width = Number(ring.props.width);
  let path = ring;
  while (path.props.d === undefined) path = path.children.find((child) => typeof child !== 'string') as typeof ring;
  const points = [...String(path.props.d).matchAll(/([MHVA])([^MHVA]*)/g)].reduce<{ x: number; y: number }[]>((all, [, command, rest]) => {
    const values = rest!.trim().split(/\s+/).map(Number);
    const last = all.at(-1) ?? { x: 0, y: 0 };
    if (command === 'H') return [...all, { x: values[0]!, y: last.y }];
    if (command === 'V') return [...all, { x: last.x, y: values[0]! }];
    return [...all, { x: values.at(-2)!, y: values.at(-1)! }];
  }, []);
  expect(points[0]).toEqual({ x: width / 2, y: Math.min(...points.map((point) => point.y)) });
  expect(points.at(-1)).toEqual(points[0]);
  const turn = (point: { x: number; y: number }) => Math.atan2(point.y - width / 2, point.x - width / 2);
  const sweep = points.slice(1).map((point, index) => ((turn(point) - turn(points[index]!) + 3 * Math.PI) % (2 * Math.PI)) - Math.PI);
  expect(sweep.every((step) => step >= 0)).toBe(true);
  expect(sweep.reduce((sum, step) => sum + step, 0)).toBeCloseTo(2 * Math.PI);
});

test('Send expands its touch target without overlapping Stop, while Stop stays compact', async () => {
  const view = await render(<ComposerField text="Hello" attached={false} placeholder="Ask" editable mode="send" sendDisabled={false} attachDisabled={false}
    onChangeText={() => {}} onSelectionChange={() => {}} onAttach={() => {}} onSend={() => {}} />);
  expect(screen.getByRole('button', { name: 'Send' }).props.hitSlop).toEqual({ top: 8, right: 10, bottom: 10, left: 8 });
  await view.rerender(<ComposerField text="Hello" attached={false} placeholder="Ask" editable mode="send" sendDisabled={false} attachDisabled={false}
    onStop={() => {}} onChangeText={() => {}} onSelectionChange={() => {}} onAttach={() => {}} onSend={() => {}} />);
  expect(screen.getByRole('button', { name: 'Send' }).props.hitSlop).toEqual({ top: 8, right: 10, bottom: 10, left: 2 });
  expect(screen.getByRole('button', { name: 'Stop' }).props.hitSlop).toBeUndefined();
  await view.rerender(<ComposerField text="" attached={false} placeholder="Ask" editable mode="stop" sendDisabled={false} attachDisabled={false}
    onChangeText={() => {}} onSelectionChange={() => {}} onAttach={() => {}} onSend={() => {}} />);
  expect(screen.getByRole('button', { name: 'Stop' }).props.hitSlop).toBeUndefined();
  await view.rerender(<ComposerField text="" attached={false} placeholder="Ask" editable mode="idle" sendDisabled attachDisabled={false}
    onChangeText={() => {}} onSelectionChange={() => {}} onAttach={() => {}} onSend={() => {}} />);
  expect(screen.getByRole('button', { name: 'Send' }).props.hitSlop).toBeUndefined();
});
