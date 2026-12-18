import { StyleSheet, View } from 'react-native';
import { fireEvent, render, screen } from '@testing-library/react-native';
import type { TestInstance } from 'test-renderer';
import { MASCOT_GRID, PROJECT_MASCOTS } from '@minicode/core';
import { DEFAULT_APPEARANCE, deriveTheme } from '@minicode/theme';
import { MascotGlyph } from './MascotGlyph';
import { PickerGrid } from './PickerGrid';

const theme = deriveTheme(DEFAULT_APPEARANCE);
const OPTIONS = ['a', 'b', 'c', 'd', 'e', 'f', 'g'].map(value => ({ value, label: `Option ${value}` }));
const glyph = (value: string) => <View testID={`glyph-${value}`} style={{ width: 26, height: 26 }} />;

/** What places a glyph in its cell: size rules, centering, and every border, padding and margin. */
function geometry(cell: TestInstance) {
  const style = StyleSheet.flatten(cell.props.style);
  const insets = Object.entries(style).filter(([key]) => /^(border.*Width|padding|margin)/.test(key));
  return { flex: style.flex, aspectRatio: style.aspectRatio, width: style.width, alignItems: style.alignItems, justifyContent: style.justifyContent, insets };
}

// The owner's centering bug. Defects: percentage-wide cells in a wrapping row (Yoga leaves them
// shorter than wide, glyph on the bottom edge), a ring or padding only on the picked cell that
// moves its glyph, or a short last row whose cells grow wider than the rest.
test.each([
  ['tile', [['borderWidth', 1.5]]],
  ['swatch', [['borderWidth', 2], ['padding', 2]]],
] as const)('a %s pick keeps its glyph centered in a square cell, in rows that never wrap', async (variant, insets) => {
  await render(<PickerGrid variant={variant} options={OPTIONS} value="c" columns={5} onChange={() => {}} glyph={glyph} />);
  const cells = OPTIONS.map(option => screen.getByRole('radio', { name: option.label }));
  const square = { flex: 1, aspectRatio: 1, width: undefined, alignItems: 'center', justifyContent: 'center', insets };
  for (const cell of cells) expect(geometry(cell)).toEqual(square);
  const rows = [cells[0].parent!, cells[5].parent!];
  for (const row of rows) {
    expect(StyleSheet.flatten(row.props.style)).toMatchObject({ flexDirection: 'row' });
    expect(StyleSheet.flatten(row.props.style).flexWrap).toBeUndefined();
    expect(row.children).toHaveLength(5);
    for (const slot of row.children) expect(geometry(slot as TestInstance)).toEqual(square);
  }
});

// The selection marks (mockup `.igrid`, `.swatches`). Defect: a pick that shows no change, or a ring
// drawn by adding a border instead of coloring the one every cell has.
test('a picked tile takes the selection fill and ring, a picked swatch its ring', async () => {
  await render(<>
    <PickerGrid options={OPTIONS.slice(0, 2)} value="a" columns={2} onChange={() => {}} glyph={glyph} />
    <PickerGrid variant="swatch" options={OPTIONS.slice(2, 4)} value="c" columns={2} onChange={() => {}} glyph={glyph} />
  </>);
  expect(screen.getByRole('radio', { name: 'Option a' })).toHaveStyle({ backgroundColor: theme.fillSelected, borderColor: theme.textTertiary });
  expect(screen.getByRole('radio', { name: 'Option b' })).toHaveStyle({ backgroundColor: theme.fillSubtle, borderColor: 'transparent' });
  expect(screen.getByRole('radio', { name: 'Option c' })).toHaveStyle({ borderColor: theme.text });
  expect(screen.getByRole('radio', { name: 'Option d' })).toHaveStyle({ borderColor: 'transparent' });
});

// Defects: the checked state not following the value, or a pick of the current choice dropped, which
// would leave the machine icon sheet open.
test('cells are radios with their labels, and every tap reports its value', async () => {
  const onChange = jest.fn();
  await render(<PickerGrid options={OPTIONS} value="b" columns={4} onChange={onChange} glyph={glyph} />);
  expect(screen.getAllByRole('radio')).toHaveLength(OPTIONS.length);
  expect(screen.getByRole('radio', { name: 'Option b' })).toBeChecked();
  expect(screen.getByRole('radio', { name: 'Option a' })).not.toBeChecked();
  await fireEvent.press(screen.getByRole('radio', { name: 'Option e' }));
  await fireEvent.press(screen.getByRole('radio', { name: 'Option b' }));
  expect(onChange.mock.calls).toEqual([['e'], ['b']]);
});

// The owner's centering bug, in the art. Defect: a mascot drawn in the plain 8×8 box, so one with a
// blank bottom row (the invader, robot, skull, crab) sits half a pixel high in its cell.
test('every mascot glyph centers its painted pixels', async () => {
  for (const mascot of PROJECT_MASCOTS) {
    await render(<MascotGlyph mascot={mascot} color="#fff" size={26} />);
    const { minX, minY, vbWidth, vbHeight } = screen.container.queryAll(node => node.props.vbWidth !== undefined)[0].props;
    expect([vbWidth, vbHeight]).toEqual([MASCOT_GRID, MASCOT_GRID]);
    const rows = mascot.rest.map((row, y) => ({ y, xs: [...row].flatMap((pixel, x) => pixel === '#' ? [x] : []) })).filter(row => row.xs.length);
    const top = rows[0].y, bottom = rows[rows.length - 1].y + 1;
    const left = Math.min(...rows.flatMap(row => row.xs)), right = Math.max(...rows.flatMap(row => row.xs)) + 1;
    expect({ mascot: mascot.name, above: top - minY, left: left - minX }).toEqual({ mascot: mascot.name, above: minY + MASCOT_GRID - bottom, left: minX + MASCOT_GRID - right });
  }
});
