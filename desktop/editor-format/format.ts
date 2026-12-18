import {
  MAX_FORMAT_CHARS,
  formatText,
} from "./formatter";

export type FormatOutcome =
  | { kind: "formatted"; text: string; cursor: number }
  | { kind: "too-large"; limit: number; actual: number }
  | { kind: "skipped" };

export async function minicodeFormat(
  path: string,
  source: string,
  cursor: number,
): Promise<FormatOutcome> {
  if (source.length > MAX_FORMAT_CHARS) {
    return { kind: "too-large", limit: MAX_FORMAT_CHARS, actual: source.length };
  }
  const result = await formatText(path, source, cursor);
  if (!result) return { kind: "skipped" };
  return { kind: "formatted", text: result.formatted, cursor: result.cursorOffset };
}

(globalThis as { minicodeFormat?: typeof minicodeFormat }).minicodeFormat =
  minicodeFormat;
