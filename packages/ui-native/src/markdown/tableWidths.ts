/** A font's advances of ASCII 32–126 in thousandths of an em, regular and semibold. */
export type FontAdvances = { regular: readonly number[]; semibold: readonly number[] };

/**
 * The system font measured with CoreText at 13.5 pt, Minicode's cell size (macOS 26
 * `NSFont.systemFont`, the SF Pro iOS draws). Kerning only narrows a run, so a sum of advances
 * never reads short.
 */
export const SYSTEM_FONT: FontAdvances = {
  regular: [
    273, 303, 469, 622, 622, 917, 703, 289, 374, 374, 463, 622, 289, 463, 289, 296, 622, 456, 595, 619, 635, 610, 628, 561,
    630, 628, 289, 289, 622, 622, 622, 504, 910, 666, 649, 708, 718, 587, 564, 738, 734, 259, 530, 650, 560, 866, 734, 763,
    627, 763, 645, 629, 625, 729, 666, 959, 670, 647, 653, 374, 296, 374, 622, 575, 492, 543, 606, 551, 606, 563, 354, 601,
    580, 239, 238, 535, 245, 862, 575, 583, 602, 601, 373, 515, 355, 575, 534, 766, 516, 535, 531, 374, 250, 374, 622,
  ],
  semibold: [
    258, 331, 527, 648, 648, 987, 724, 321, 403, 403, 471, 648, 321, 471, 321, 315, 656, 486, 620, 645, 663, 638, 658, 583,
    665, 658, 321, 321, 648, 648, 648, 533, 915, 703, 672, 724, 731, 604, 580, 747, 760, 291, 570, 682, 577, 886, 750, 773,
    651, 773, 671, 653, 642, 744, 696, 986, 703, 680, 662, 403, 315, 403, 648, 603, 492, 567, 629, 569, 629, 582, 383, 624,
    608, 264, 264, 572, 271, 901, 603, 601, 625, 625, 407, 542, 386, 603, 560, 812, 552, 569, 548, 403, 276, 403, 648,
  ],
};

/**
 * One character's advance in ems. Outside ASCII, the system font's measurement for every font:
 * Latin, Cyrillic and punctuation reach 0.9 (→ 0.897, — 0.866, ж 0.776), CJK takes 1.0 (漢 0.992),
 * emoji 1.41 (✅ 🚀 1.407).
 */
function advance(char: string, font: FontAdvances, bold: boolean): number {
  const code = char.codePointAt(0) ?? 0;
  if (code >= 32 && code <= 126) return (bold ? font.semibold : font.regular)[code - 32]! / 1000;
  if (code >= 0x1F000 || (code >= 0x2600 && code < 0x2800)) return 1.41;
  return code >= 0x1100 ? 1 : 0.9;
}

/** `text` on one line at `size` points in `font`. */
export function textWidth(text: string, size: number, font: FontAdvances, bold = false): number {
  let ems = 0;
  for (const char of text) ems += advance(char, font, bold);
  return ems * size;
}

/** A column's widest cell on one line and its widest piece no line break can split, padding included. */
export type ColumnExtent = { line: number; word: number };

/**
 * A column takes at most 80% of the text's width, so the next one always shows beside it and a
 * table that scrolls says so without a scroll bar (D113: about 70% of a 375 pt iPhone's width,
 * which is 0.84 of its 313 pt of text, taken down to 0.8).
 */
export const COLUMN_MAX = 0.8;
/**
 * A column of prose wraps no narrower than a third of the text's width unless its content is
 * narrower, so three such columns fit side by side and a fourth scrolls (D113). On a 375 pt
 * iPhone that is 104 pt, about 13 characters of 13.5 pt text a line.
 */
export const COLUMN_MIN = 1 / 3;

/**
 * Column widths for a table in `room` points, as a browser lays out an automatic table: each
 * column as wide as its widest cell up to `COLUMN_MAX`; when those do not fit, narrower columns
 * keep their width and the wider ones wrap, sharing the room by how much more they would take;
 * when even every column at its floor (its longest word, at least `COLUMN_MIN`, at most its
 * width) does not fit, the columns take their floors and the table scrolls.
 */
export function columnWidths(columns: readonly ColumnExtent[], room: number): { widths: number[]; scrolls: boolean } {
  const sum = (values: readonly number[]) => values.reduce((total, value) => total + value, 0);
  const widths = columns.map(column => Math.ceil(Math.min(column.line, COLUMN_MAX * room)));
  const floors = columns.map((column, index) => Math.min(widths[index]!, Math.max(Math.ceil(column.word), Math.floor(COLUMN_MIN * room))));
  if (sum(widths) <= room) return { widths, scrolls: false };
  if (sum(floors) > room) return { widths: floors, scrolls: true };
  const spare = room - sum(floors);
  const wanted = sum(widths) - sum(floors);
  return { widths: floors.map((floor, index) => floor + spare * (widths[index]! - floor) / wanted), scrolls: false };
}
