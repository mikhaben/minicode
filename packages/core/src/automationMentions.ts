export type AutomationMention = { id: string; name: string };
export type AutomationMentionPart = { text: string } | { automation: AutomationMention };

const LINK_OPEN = "[@@";
const LINK_TARGET = "](automation:";
const ID_CHAR = /[A-Za-z0-9_-]/;

const escaped = (name: string) => name.replace(/[\\\]]/g, (ch) => `\\${ch}`).replace(/[\r\n]/g, " ");

export function automationMentionText(mention: AutomationMention): string {
  return `${LINK_OPEN}${escaped(mention.name)}${LINK_TARGET}${mention.id})`;
}

function mentionAt(text: string, at: number): { mention: AutomationMention; end: number } | null {
  if (!text.startsWith(LINK_OPEN, at)) return null;
  let index = at + LINK_OPEN.length;
  let name = "";
  for (;;) {
    const ch = text[index];
    if (ch === undefined || ch === "\n") return null;
    if (ch === "\\") {
      const next = text[index + 1];
      if (next === undefined) return null;
      name += next;
      index += 2;
      continue;
    }
    if (ch === "]") break;
    name += ch;
    index += 1;
  }
  if (!text.startsWith(LINK_TARGET, index)) return null;
  let end = index + LINK_TARGET.length;
  const idStart = end;
  while (end < text.length && ID_CHAR.test(text[end]!)) end += 1;
  const trimmed = name.trim();
  if (end === idStart || text[end] !== ")" || !trimmed) return null;
  return { mention: { id: text.slice(idStart, end), name: trimmed }, end: end + 1 };
}

export function automationMentionParts(text: string): AutomationMentionPart[] {
  const parts: AutomationMentionPart[] = [];
  let plain = "";
  let at = 0;
  while (at < text.length) {
    const found = mentionAt(text, at);
    if (found) {
      if (plain) parts.push({ text: plain });
      plain = "";
      parts.push({ automation: found.mention });
      at = found.end;
      continue;
    }
    plain += text[at];
    at += 1;
  }
  if (plain) parts.push({ text: plain });
  return parts;
}

export function readableAutomationText(text: string): string {
  return automationMentionParts(text).map((part) => ("automation" in part ? part.automation.name : part.text)).join("");
}

const SIGIL = "@@";
const SPACE = /\s/u;
const WORD = /[\p{Alphabetic}\p{N}_]/u;

const startsMention = (text: string, at: number) =>
  text.startsWith(SIGIL, at) && (at === 0 || SPACE.test(text[at - 1]!));

export function automationComposerText(text: string): { text: string; automations: AutomationMention[] } {
  const automations: AutomationMention[] = [];
  const shown = automationMentionParts(text).map((part) => {
    if (!("automation" in part)) return part.text;
    automations.push(part.automation);
    return `${SIGIL}${part.automation.name}`;
  });
  return { text: shown.join(""), automations };
}

export function automationSpans(text: string, picks: readonly AutomationMention[]): { start: number; end: number; pick: number }[] {
  if (!picks.length) return [];
  const longest = picks.map((pick, index) => ({ index, name: pick.name })).sort((a, b) => b.name.length - a.name.length);
  const used = picks.map(() => false);
  const spans: { start: number; end: number; pick: number }[] = [];
  let at = 0;
  while (at + 1 < text.length) {
    if (!startsMention(text, at)) { at += 1; continue; }
    const after = at + SIGIL.length;
    const fits = longest.filter(({ name }) => text.startsWith(name, after) && (after + name.length === text.length || !WORD.test(text[after + name.length]!)));
    const length = fits[0]?.name.length;
    if (length === undefined) { at = after; continue; }
    const same = fits.filter(({ name }) => name.length === length).map(({ index }) => index);
    const pick = Math.min(...(same.some((index) => !used[index]) ? same.filter((index) => !used[index]) : same));
    used[pick] = true;
    spans.push({ start: at, end: after + length, pick });
    at = after + length;
  }
  return spans;
}

export function automationOutgoingText(text: string, picks: readonly AutomationMention[]): string {
  let out = "";
  let from = 0;
  for (const span of automationSpans(text, picks)) {
    out += text.slice(from, span.start) + automationMentionText(picks[span.pick]!);
    from = span.end;
  }
  return out + text.slice(from);
}
