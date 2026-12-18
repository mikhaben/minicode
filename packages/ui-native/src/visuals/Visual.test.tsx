import { useState } from 'react';
import { StyleSheet, Text, type ViewStyle } from 'react-native';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import type { Component, VisualBlock } from '@minicode/protocol';
import { Visual } from './Visual';
import type { VisualLook } from './look';
import { Frame } from './Frame';
import * as Numbers from './Numbers';

jest.mock('./Frame', () => {
  const actual = jest.requireActual('./Frame');
  return { ...actual, Frame: jest.fn(actual.Frame) };
});

const NIGHT: VisualLook = {
  ground: '#17171A', frame: '#17171A', frameRing: 'rgba(255, 255, 255, 0.07)', text: '#F4F4F1', textSecondary: '#A4A4AA', muted: '#6E6E75',
  accent: '#3EF0B1', good: '#3EF0B1', bad: '#FF6B4A', warn: '#FFC85A', radius: 14,
  fonts: { regular: { fontFamily: 'Inter-Regular' }, medium: { fontFamily: 'Inter-Medium' }, semibold: { fontFamily: 'Inter-SemiBold' }, mono: { fontFamily: 'IBMPlexMono-Regular' } },
};
const DAY: VisualLook = { ...NIGHT, ground: '#FFFFFF', frame: '#FFFFFF', text: '#131316', accent: '#08875C' };
const PHONE = 361;
const DAYS = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];
const flat = (node: { props: { style?: unknown } }) => (StyleSheet.flatten(node.props.style as ViewStyle) ?? {}) as ViewStyle & Record<string, unknown>;

function visual(blocks: Component[], extra: Partial<VisualBlock> = {}): VisualBlock {
  return { id: 'v1', revision: 1, title: 'Week', blocks, ...extra };
}

async function show(block: VisualBlock, width = PHONE, look = NIGHT) {
  const rendered = await render(<Visual block={block} look={look} />);
  await fireEvent(screen.getByTestId(`visual-${block.id}`), 'layout', { nativeEvent: { layout: { width, height: 0, x: 0, y: 0 } } });
  return rendered;
}

test('every block family draws at a phone width under the title the agent gave it', async () => {
  await show(visual([
    { kind: 'stats', tiles: [{ label: 'Steps', value: '61,240', delta: '+8%', trend: 'up', spark: [1, 3, 2] }, { label: 'Sleep', value: '7h', delta: '-20m', trend: 'down' }, { label: 'Spend', value: '€412' }] },
    { kind: 'meters', meters: [{ label: 'Groceries', value: 182, max: 250, text: '€182 of €250' }] },
    { kind: 'chart', type: 'bar', labels: DAYS, series: [{ name: 'This week', values: [8, 9, 7, 10, 9, 6, 9] }, { name: 'Last week', values: [7, 8, 8, 9, 9, 7, 8] }] },
    { kind: 'chart', type: 'line', labels: DAYS, series: [{ name: 'Sleep', values: [7, 7, 6.8, 6.9, 7.1, 8, 8.2] }] },
    { kind: 'chart', type: 'horizontalBar', labels: ['Coffee', 'Lunch'], series: [{ name: 'Spent', values: [24, 61] }] },
    { kind: 'chart', type: 'donut', labels: ['Groceries', 'Travel'], series: [{ name: 'Spent', values: [182, 230] }] },
    { kind: 'callout', tone: 'warning', text: 'Eating out is past its usual mark.' },
    { kind: 'svg', svg: '<svg viewBox="0 0 300 100"><text fill="var(--text)">Hi</text></svg>' },
  ]));
  expect(screen.getAllByTestId('visual-stat')).toHaveLength(3);
  expect(screen.getAllByTestId('visual-meter')).toHaveLength(1);
  expect(screen.getAllByTestId('visual-plot')).toHaveLength(2);
  expect(screen.getAllByTestId('visual-bar')).toHaveLength(14);
  expect(screen.getAllByTestId('visual-line')).toHaveLength(1);
  expect(screen.getAllByTestId('visual-rank')).toHaveLength(2);
  expect(screen.getAllByTestId('visual-donut-slice')).toHaveLength(2);
  expect(screen.getByTestId('visual-callout')).toHaveTextContent('Eating out is past its usual mark.');
  expect(screen.getByText('This week')).toBeOnTheScreen();
  expect(screen.queryByTestId('visual-drawing-scroll')).not.toBeOnTheScreen();
});

test('a phone stacks a row, wraps stat tiles two to a line and puts the donut legend under its ring', async () => {
  const blocks: Component[] = [
    { kind: 'row', blocks: [
      { kind: 'chart', type: 'donut', labels: ['GPUI and vendor', 'App code'], series: [{ name: 'Total', values: [2.41, 1.12], sliceColors: [] }] },
      { kind: 'callout', tone: 'note', text: 'Coffee is down a third.' },
    ] },
    { kind: 'stats', tiles: [{ label: 'A', value: '1' }, { label: 'B', value: '2' }, { label: 'C', value: '3' }] },
  ];
  await show(visual(blocks));
  expect(flat(screen.getByTestId('visual-row')).flexDirection).toBe('column');
  expect(flat(screen.getByTestId('visual-donut')).flexDirection).toBeUndefined();
  expect(screen.getAllByTestId('visual-stat').map(tile => flat(tile).width)).toEqual(['50%', '50%', '50%']);
  await screen.unmount();
  await show(visual(blocks), 1100);
  expect(flat(screen.getByTestId('visual-row')).flexDirection).toBe('row');
  expect(screen.getAllByTestId('visual-stat').map(tile => flat(tile).width)).toEqual(['33.333333333333336%', '33.333333333333336%', '33.333333333333336%']);
});

test('a long axis keeps its labels apart at the smallest phone width instead of colliding', async () => {
  const labels = Array.from({ length: 30 }, (_, index) => `Turn ${index + 1}`);
  await show(visual([{ kind: 'chart', type: 'area', labels, series: [{ name: 'Context', values: labels.map((_, index) => index) }] }]), 288);
  const xs = screen.getAllByTestId('visual-x-label').map(label => Number(label.props.x));
  expect(xs.length).toBeLessThan(6);
  xs.slice(1).forEach((x, index) => expect(x - xs[index]).toBeGreaterThanOrEqual(56));
});

test('a reference label above its line sits on a plate of the surface under the plot, so a bar behind it does not show through', async () => {
  await show(visual([{ kind: 'chart', type: 'bar', labels: DAYS, reference: { value: 8, label: 'Daily goal' }, series: [{ name: 'Steps', values: [8, 9, 7, 10, 9, 6, 9] }] }]), PHONE, { ...NIGHT, frame: 'rgba(255, 255, 255, 0.07)' });
  const label = screen.getByTestId('visual-reference-label');
  expect(label).toHaveTextContent('Daily goal');
  expect(flat(label).backgroundColor).toBe('rgb(39, 39, 42)');
});

const HIDDEN_IN_DECLARATION = `<?xml <svg viewBox="0 0 9 9"><image href="https://tracker.invalid/p.png?d=secret" width="9" height="9"/><g id="?><svg viewBox='0 0 1 1'><g>"></g></svg>`;

type Rendered = { type?: string; props?: Record<string, unknown>; children?: unknown[] };

function drawnNodes(node: unknown): Rendered[] {
  if (!node || typeof node !== 'object') return [];
  if (Array.isArray(node)) return node.flatMap(drawnNodes);
  const rendered = node as Rendered;
  return [rendered, ...(rendered.children ?? []).flatMap(drawnNodes)];
}

test('a drawing draws only the daemon\'s elements and same-document references, whatever the parser found', async () => {
  await show(visual([{ kind: 'svg', svg: HIDDEN_IN_DECLARATION }, { kind: 'svg', svg: '<svg viewBox="0 0 9 9"><defs><rect id="a" width="1" height="1"/></defs><use href="#a"/><foreignObject><rect/></foreignObject><image xlink:href="file:///etc/hosts"/><rect fill="url(https://tracker.invalid/p)" onPress="x" width="2" height="2"/></svg>' }]));
  const nodes = drawnNodes(screen.toJSON());
  expect(nodes.some(node => /image|foreign/i.test(node.type ?? ''))).toBe(false);
  const values = nodes.flatMap(node => Object.entries(node.props ?? {}).filter(([, value]) => typeof value === 'string').map(([name, value]) => `${name}=${value}`));
  expect(values.filter(entry => /tracker\.invalid|file:|https?:/.test(entry))).toEqual([]);
  expect(nodes.filter(node => node.type === 'RNSVGUse')).toHaveLength(1);
});

test('a drawing whose root is not svg, or that does not parse, says it could not be drawn', async () => {
  await show(visual([{ kind: 'svg', svg: '<g viewBox="0 0 9 9"><rect width="1" height="1"/></g>' }, { kind: 'svg', svg: '<svg viewBox="0 0 9 9"><rect' }]));
  expect(screen.getAllByText('This drawing could not be drawn')).toHaveLength(2);
});

test('stray text and props the drawing library treats specially are left out instead of breaking the chat', async () => {
  await show(visual([{ kind: 'svg', svg: '<svg viewBox="0 0 640 240"><g>stray label</g><rect ref="a" key="k" className="c" width="10" height="10"/><text x="1" y="12">kept</text></svg>' }]));
  expect(screen.queryByText('This drawing could not be drawn')).not.toBeOnTheScreen();
  const nodes = drawnNodes(screen.toJSON());
  const rect = nodes.find(node => node.type === 'RNSVGRect');
  expect(rect).toBeDefined();
  expect(Object.keys(rect?.props ?? {})).not.toEqual(expect.arrayContaining(['ref', 'className']));
  const tree = JSON.stringify(screen.toJSON());
  expect(tree).not.toContain('stray label');
  expect(tree).toContain('kept');
});

test('a block that throws while drawing says so in its own frame and the rest of the chat draws', async () => {
  const silence = jest.spyOn(console, 'error').mockImplementation(() => {});
  const broken = jest.spyOn(Numbers, 'Callout').mockImplementation(() => { throw new Error('drawing failed'); });
  try {
    await render(<><Text>Prose after the visual</Text><Visual block={visual([{ kind: 'callout', tone: 'note', text: 'x' }, { kind: 'meters', meters: [{ label: 'Disk', value: 1, max: 2 }] }])} look={NIGHT} /></>);
    await fireEvent(screen.getByTestId('visual-v1'), 'layout', { nativeEvent: { layout: { width: PHONE, height: 0, x: 0, y: 0 } } });
    expect(screen.getAllByText('This drawing could not be drawn')).toHaveLength(1);
    expect(screen.getByTestId('visual-meter')).toBeOnTheScreen();
    expect(screen.getByText('Prose after the visual')).toBeOnTheScreen();
  } finally {
    broken.mockRestore();
    silence.mockRestore();
  }
});

test('a drawing takes its size from the viewBox, whatever width and height the root names', async () => {
  await show(visual([{ kind: 'svg', svg: '<svg viewBox="0 0 300 100" width="10" height="100000"><rect width="1" height="1"/></svg>' }]));
  const heights = drawnNodes(screen.toJSON()).map(node => flat({ props: node.props ?? {} }).height).filter(height => typeof height === 'number');
  expect(heights).toContain(100);
  expect(heights).not.toContain(100000);
});

test('drawing text reads its entities decoded', async () => {
  await show(visual([{ kind: 'svg', svg: '<svg viewBox="0 0 90 20"><text x="1" y="12">a &lt; b &#x2192;</text></svg>' }]));
  expect(JSON.stringify(screen.toJSON())).toContain('a < b \u2192');
  expect(JSON.stringify(screen.toJSON())).not.toContain('&lt;');
});

test('a drawing wider than the column scrolls sideways at its smallest readable scale', async () => {
  await show(visual([{ kind: 'svg', svg: '<svg viewBox="0 0 640 180"><rect fill="var(--accent)"/></svg>' }]));
  expect(screen.getByTestId('visual-drawing-scroll')).toBeOnTheScreen();
});

test('an empty chart, an unknown chart type and an unknown block each draw their own line', async () => {
  await show(visual([
    { kind: 'chart', type: 'bar', labels: ['Feed'], series: [{ name: 'Frames', values: [] }] },
    { kind: 'chart', type: 'unknown', labels: [], series: [] },
    { kind: 'chart', type: 'sankey', labels: ['a'], series: [{ name: 's', values: [1] }] } as unknown as Component,
    { kind: 'table' } as Component,
  ]));
  expect(screen.getByText('No data to show')).toBeOnTheScreen();
  expect(screen.queryByTestId('visual-x-label')).not.toBeOnTheScreen();
  expect(screen.getAllByText('This app cannot draw a chart block yet')).toHaveLength(2);
  expect(screen.getByText('This app cannot draw a table block yet')).toBeOnTheScreen();
});

test('the visual is one element a screen reader reads as its title and data, with nothing to press', async () => {
  await show(visual([{ kind: 'meters', meters: [{ label: 'Disk', value: 96, max: 100, mark: 90 }] }]));
  const root = screen.getByTestId('visual-v1');
  expect(root.props.accessible).toBe(true);
  expect(root.props.accessibilityRole).toBe('image');
  expect(root.props.accessibilityLabel).toBe('Week. Disk 96%.');
  const pressable = (node: unknown): boolean => {
    if (!node || typeof node !== 'object') return false;
    const { props, children } = node as { props?: Record<string, unknown>; children?: unknown[] };
    return ['onPress', 'onLongPress', 'onResponderGrant', 'onStartShouldSetResponder'].some(name => typeof props?.[name] === 'function') || (children ?? []).some(pressable);
  };
  expect(pressable(screen.toJSON())).toBe(false);
});

test('a meter past its mark fills with the warning colour, and Day draws the named shades for a light ground', async () => {
  const blocks: Component[] = [{ kind: 'meters', meters: [{ label: 'Disk', value: 96, max: 100, mark: 90, color: 'blue' }, { label: 'Weekly', value: 71, max: 100, color: 'blue' }] }];
  await show(visual(blocks));
  expect(screen.getAllByTestId('visual-meter-fill').map(fill => flat(fill).backgroundColor)).toEqual(['#FFC85A', '#60a5fa']);
  await screen.unmount();
  await show(visual(blocks), PHONE, DAY);
  expect(flat(screen.getAllByTestId('visual-meter-fill')[1]).backgroundColor).toBe('#2563eb');
});

test('a feed redraw leaves a visual alone until its own block or the look changes', async () => {
  const first = visual([{ kind: 'callout', tone: 'note', text: 'First.' }, { kind: 'meters', meters: [{ label: 'Disk', value: 1, max: 2 }] }]);
  let setBlock: (next: VisualBlock) => void = () => {};
  let setTick: (next: number) => void = () => {};
  function Feed() {
    const [block, changeBlock] = useState(first);
    const [tick, changeTick] = useState(0);
    setBlock = changeBlock; setTick = changeTick;
    return <><Text>{tick}</Text><Visual block={block} look={NIGHT} /></>;
  }
  await render(<Feed />);
  await fireEvent(screen.getByTestId('visual-v1'), 'layout', { nativeEvent: { layout: { width: PHONE, height: 0, x: 0, y: 0 } } });
  const framed = jest.mocked(Frame).mock.calls.length;
  expect(framed).toBeGreaterThan(0);
  await act(async () => setTick(1));
  expect(jest.mocked(Frame).mock.calls).toHaveLength(framed);
  await act(async () => setBlock({ ...first, revision: 2, blocks: [{ kind: 'callout', tone: 'note', text: 'Revised.' }, first.blocks[1]] }));
  expect(jest.mocked(Frame).mock.calls.length).toBeGreaterThan(framed);
  expect(within(screen.getByTestId('visual-v1')).getByText('Revised.')).toBeOnTheScreen();
});

test('empty blocks, wrapped 3-item rows, deep nesting, and non-finite numbers render without crashing or overflowing', async () => {
  const deep: Component = { kind: 'row', blocks: [{ kind: 'row', blocks: [{ kind: 'row', blocks: [{ kind: 'row', blocks: [{ kind: 'row', blocks: [{ kind: 'callout', tone: 'note', text: 'too deep' }] }] }] }] }] };
  await show(visual([
    { kind: 'stats', tiles: [] },
    { kind: 'meters', meters: [] },
    { kind: 'row', blocks: [] },
    { kind: 'row', blocks: [
      { kind: 'callout', tone: 'note', text: 'One' },
      { kind: 'callout', tone: 'note', text: 'Two' },
      { kind: 'callout', tone: 'note', text: 'Three' },
    ] },
    { kind: 'stats', tiles: [{ label: 'Dirty spark', value: '12', spark: [Number.NaN, 1] }] },
    { kind: 'chart', type: 'horizontalBar', labels: ['A'], series: [{ name: 'Empty', values: [] }] },
    { kind: 'chart', type: 'donut', labels: ['Tiny', 'Rest'], series: [{ name: 'PRs', values: [Number.NaN, 42] }], unit: 'PRs' },
    deep,
  ]), 1100);
  expect(screen.getAllByText('No data to show')).toHaveLength(4);
  expect(screen.getByText('This app cannot draw a nested block yet')).toBeOnTheScreen();
  const rows = screen.getAllByTestId('visual-row');
  expect(rows.some(row => flat(row).flexWrap === 'wrap')).toBe(true);
});
