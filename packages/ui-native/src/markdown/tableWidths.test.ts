import { COLUMN_MAX, COLUMN_MIN, columnWidths, SYSTEM_FONT, textWidth } from './tableWidths';

/** The text width beside 13.5 pt cells on a 375 pt iPhone (375 − Minicode's `MARKDOWN_INSET`). */
const ROOM = 313;
const sum = (values: readonly number[]) => values.reduce((total, value) => total + value, 0);

// The advance tables against the CoreText measurements they came from. Defects: a table read one
// character off, so every width is another letter's; semibold read for regular text.
test('text widths add the measured advances of the system font', () => {
  expect(textWidth('about 2 GB', 13.5, SYSTEM_FONT)).toBeCloseTo(5.19 * 13.5, 1);
  expect(textWidth('correct and passes', 13.5, SYSTEM_FONT)).toBeCloseTo(8.873 * 13.5, 1);
  expect(textWidth('Result', 13.5, SYSTEM_FONT, true)).toBeGreaterThan(textWidth('Result', 13.5, SYSTEM_FONT));
  expect(textWidth('漢🚀', 10, SYSTEM_FONT)).toBeCloseTo(24.1, 5);
});

// D113. Defects: a table that fits wrapped or stretched anyway; a long column taking the whole
// text, so the next one is off screen; a short column squeezed to share the room evenly; a table
// that cannot fit squeezed below its columns' floors instead of scrolling.
test('columns take their widths when they fit, share the room by what they lack when not, and scroll below their floors', () => {
  expect(columnWidths([{ line: 60, word: 40 }, { line: 120, word: 60 }], ROOM)).toEqual({ widths: [60, 120], scrolls: false });
  expect(columnWidths([{ line: 900, word: 80 }], ROOM)).toEqual({ widths: [Math.ceil(COLUMN_MAX * ROOM)], scrolls: false });

  // The owner's Test | Result table: the short column keeps its width, the long one wraps in the rest.
  const squeezed = columnWidths([{ line: 100, word: 60 }, { line: 900, word: 80 }], ROOM);
  expect(squeezed.scrolls).toBe(false);
  expect(squeezed.widths[0]).toBe(100);
  expect(sum(squeezed.widths)).toBeCloseTo(ROOM, 5);

  // Three columns of prose fit side by side; a fourth scrolls, each column at its floor.
  const three = columnWidths(Array(3).fill({ line: 600, word: 70 }), ROOM);
  expect(three.scrolls).toBe(false);
  for (const width of three.widths) expect(width).toBeCloseTo(ROOM / 3, 5);
  const floor = Math.floor(COLUMN_MIN * ROOM);
  expect(columnWidths(Array(4).fill({ line: 600, word: 70 }), ROOM)).toEqual({ widths: [floor, floor, floor, floor], scrolls: true });

  // An unbreakable value wider than the text stops at the cap, so the next column shows beside it.
  const wide = columnWidths([{ line: 900, word: 900 }, { line: 300, word: 200 }], ROOM);
  expect(wide).toEqual({ widths: [Math.ceil(COLUMN_MAX * ROOM), 200], scrolls: true });
  expect(ROOM - wide.widths[0]!).toBeGreaterThan(60);
});
