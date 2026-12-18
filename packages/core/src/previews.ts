const REPLY_SCAN_CHARS = 2000;

/** The first `max` prose lines of a reply. Markers, fenced code and rules drop out. */
export function previewLines(text: string, max: number): string[] {
  const lines: string[] = [];
  let fenced = false;
  for (const raw of text.slice(0, REPLY_SCAN_CHARS).split(/\r?\n/)) {
    const line = raw.trim();
    if (line.startsWith("```")) {
      fenced = !fenced;
      continue;
    }
    if (fenced) continue;
    const plain = line
      .replace(/^(?:[#>]+|[-*+]|\d+[.)])\s+/, "")
      .replace(/\*\*|`/g, "")
      .replace(/\s+/g, " ")
      .trim();
    // Rules, table separators and lone punctuation read as noise in a preview.
    if (!/[\p{L}\p{N}]/u.test(plain)) continue;
    lines.push(plain);
    if (lines.length === max) break;
  }
  return lines;
}

/** `text` collapsed to one line around the first match of `query`, with ellipses where cut. */
export function snippetAround(
  text: string,
  query: string,
  radius = 42,
): string {
  const compact = text.replace(/\s+/g, " ").trim();
  const needle = query.trim().toLowerCase();
  if (!compact) return "";
  if (!needle) {
    return compact.length > radius * 2
      ? `${compact.slice(0, radius * 2)}…`
      : compact;
  }
  const index = compact.toLowerCase().indexOf(needle);
  if (index < 0) {
    return compact.length > radius * 2
      ? `${compact.slice(0, radius * 2)}…`
      : compact;
  }
  const start = Math.max(0, index - radius);
  const end = Math.min(compact.length, index + needle.length + radius);
  let snippet = compact.slice(start, end).trim();
  if (start > 0) snippet = `…${snippet}`;
  if (end < compact.length) snippet = `${snippet}…`;
  return snippet;
}

/** A note's body as one line of at most 120 characters, without its title, headings or code. */
export function notePreview(text: string, title: string): string {
  const parts: string[] = [];
  let inFence = false;
  for (const line of text.split(/\r?\n/)) {
    if (/^\s*```/.test(line)) {
      inFence = !inFence;
      continue;
    }
    if (inFence || /^\s{0,3}#{1,6}\s+/.test(line)) continue;
    const trimmed = line.trim();
    if (!trimmed || trimmed === "---") continue;
    const next = unwrapMarkdown(trimmed.replace(/^[-*+]\s+/, ""));
    if (!next || next === title) continue;
    parts.push(next);
    if (parts.join(" ").length >= 120) break;
  }
  const preview = parts.join(" ");
  if (!preview) return "";
  return preview.length > 120 ? `${preview.slice(0, 119)}…` : preview;
}

/** Markdown inline text without images, link targets or emphasis markers. */
export function unwrapMarkdown(value: string): string {
  return value
    .replace(/!\[[^\]]*]\([^)]*\)/g, "")
    .replace(/\[([^\]]+)]\([^)]*\)/g, "$1")
    .replace(/[*_`]+/g, "")
    .trim();
}
