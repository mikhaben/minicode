import { splitMarkdownFrontmatter } from "./markdownFrontmatter";

/**
 * A SKILL.md split for its reader: the frontmatter's description and tags, or the block as written
 * when it is not the YAML this reads, then the body. A file without frontmatter is all body.
 */
export type SkillDocument =
  | { header: { description: string; tags: readonly string[] }; body: string }
  | { header: { source: string }; body: string }
  | { header: undefined; body: string };

type Value = string | readonly string[];
type Entry = { key: string; value: Value };

/** Keys whose plain value is a list, written `allowed-tools: Read, Grep` or `allowed-tools: Read Grep`. */
const LIST_KEYS = new Set(["allowed-tools", "disallowed-tools", "tools", "tags"]);
const KEY = /^([A-Za-z0-9_][\w.-]*)[ \t]*:(?:[ \t]+(.*))?$/;
const BLOCK = /^([|>])[+-]?\d?[+-]?[ \t]*(?:#.*)?$/;
const ITEM = /^([ \t]*)-(?:[ \t]+(.*))?$/;
const indent = (line: string) => /^[ \t]*/.exec(line)![0].length;
const blank = (line: string) => line.trim() === "";
const comment = (line: string) => /^[ \t]*#/.test(line);

/** A one-line scalar: quoted with its escapes, or plain up to a ` #` comment. `undefined` when a quote never closes. */
function scalar(text: string): string | undefined {
  const value = text.trim();
  if (value.startsWith('"')) {
    const match = /^"((?:[^"\\]|\\.)*)"[ \t]*(?:#.*)?$/.exec(value);
    return match ? match[1].replace(/\\(["\\/])/g, "$1").replace(/\\n/g, "\n").replace(/\\t/g, "\t") : undefined;
  }
  if (value.startsWith("'")) {
    const match = /^'((?:[^']|'')*)'[ \t]*(?:#.*)?$/.exec(value);
    return match ? match[1].replace(/''/g, "'") : undefined;
  }
  return value.replace(/(?:^|[ \t]+)#.*$/, "");
}

/** `text` cut where `separator` matches outside brackets, so `Bash(git add:*, git commit:*)` stays whole. */
function split(text: string, separator: RegExp): string[] {
  const out: string[] = [];
  let depth = 0, start = 0;
  for (let at = 0; at < text.length; at++) {
    const char = text[at];
    if ("([{".includes(char)) depth++;
    else if (")]}".includes(char)) depth--;
    else if (depth === 0 && separator.test(char)) { out.push(text.slice(start, at)); start = at + 1; }
  }
  out.push(text.slice(start));
  return out.map((item) => item.trim()).filter(Boolean);
}
/** A list written as one string: comma-separated as Claude Code writes it, else space-separated as the Agent Skills spec does. */
function items(text: string): string[] {
  const listed = split(text, /,/);
  return listed.length > 1 ? listed : split(text, /[ \t]/);
}

/** `>` folds lines into one paragraph per blank line, `|` keeps them; both drop the block's indent. */
function blockScalar(style: string, lines: readonly string[]): string {
  const content = lines.filter((line) => !blank(line));
  const margin = Math.min(...content.map(indent));
  const kept = lines.map((line) => blank(line) ? "" : line.slice(margin));
  if (style === "|") return kept.join("\n").trimEnd();
  return kept.reduce((text, line) => !line ? `${text}\n` : !text || text.endsWith("\n") ? text + line : `${text} ${line}`, "").trim();
}

/** The value after `key:` with the lines indented under it; `undefined` when it is YAML this does not read. */
function parseValue(key: string, rest: string, lines: readonly string[]): Value | { nested: Entry[] } | undefined {
  const head = rest.trim();
  const block = BLOCK.exec(head);
  if (block) return blockScalar(block[1], lines);
  const content = lines.filter((line) => !blank(line) && !comment(line));
  if (head.startsWith("{")) return undefined;
  if (head.startsWith("[")) {
    const flow = [head, ...content.map((line) => line.trim())].join(" ").replace(/[ \t]+#.*$/, "");
    if (!flow.endsWith("]")) return undefined;
    const listed = split(flow.slice(1, -1), /,/).map(scalar);
    return listed.every((item) => item !== undefined) ? listed as string[] : undefined;
  }
  if (head.startsWith('"') || head.startsWith("'")) return scalar([head, ...content.map((line) => line.trim())].join(" "));
  const text = scalar(head);
  if (text) {
    // A plain scalar may run on over the lines indented under it.
    const whole = [text, ...content.map((line) => line.trim())].join(" ");
    return LIST_KEYS.has(key) ? items(whole) : whole;
  }
  if (!content.length) return "";
  // A sequence (`- item` lines) or one level of mapping (`sub: value` lines), each item one line.
  const sequence = content.map((line) => ITEM.exec(line));
  if (sequence.every((match) => match && match[1].length === sequence[0]![1].length)) {
    const listed = sequence.map((match) => scalar(match![2] ?? ""));
    return listed.every((item) => item !== undefined) ? listed as string[] : undefined;
  }
  const margin = indent(content[0]);
  const entries: Entry[] = [];
  for (const line of content) {
    const match = indent(line) === margin ? KEY.exec(line.slice(margin)) : null;
    const text = match ? scalar(match[2] ?? "") : undefined;
    if (!match || text === undefined || BLOCK.test(text) || text.startsWith("[") || text.startsWith("{")) return undefined;
    entries.push({ key: match[1], value: LIST_KEYS.has(match[1]) ? items(text) : text });
  }
  return { nested: entries };
}

/**
 * The frontmatter's keys in order, for the subset skills use: plain, quoted, folded (`>`) and
 * literal (`|`) scalars, sequences as `- item` lines or `[a, b]`, one level of nested keys, and
 * `#` comments, which it skips. `undefined` for anything else.
 */
export function parseFrontmatter(source: string): Entry[] | undefined {
  const lines = source.split(/\r?\n/);
  const entries: Entry[] = [];
  for (let at = 0; at < lines.length;) {
    const line = lines[at++];
    if (blank(line) || comment(line)) continue;
    const match = KEY.exec(line);
    if (!match) return undefined;
    // Its lines: those indented under it, blank ones, and `- item` lines, which YAML lets start at the key's column.
    const start = at;
    while (at < lines.length && (blank(lines[at]) || /^[ \t]/.test(lines[at]) || /^-([ \t]|$)/.test(lines[at]))) at++;
    const parsed = parseValue(match[1], match[2] ?? "", lines.slice(start, at));
    if (parsed === undefined) return undefined;
    if (typeof parsed === "object" && "nested" in parsed) entries.push(...parsed.nested);
    else entries.push({ key: match[1], value: parsed });
  }
  return entries;
}

/**
 * The reader's header from the frontmatter: the description, and a tag per other key ("model:
 * sonnet"). `allowed-tools`, the standard list, is a tag per tool, since a tool's name says what it
 * is; any other list is a tag per item with its key. The name is the reader's title, so it is dropped.
 */
export function skillDocument(text: string): SkillDocument {
  const { metadata, body } = splitMarkdownFrontmatter(text);
  if (metadata === null) return { header: undefined, body };
  const entries = parseFrontmatter(metadata);
  if (!entries) return { header: { source: metadata }, body };
  let description = "";
  const tags: string[] = [];
  for (const { key, value } of entries) {
    if (key === "name") continue;
    if (key === "description") description = typeof value === "string" ? value : value.join(", ");
    else if (typeof value === "string") { if (value) tags.push(`${key}: ${value}`); }
    else tags.push(...value.map((item) => key === "allowed-tools" ? item : `${key}: ${item}`));
  }
  return { header: { description, tags }, body };
}

/** Frontmatter this can't read, as a yaml code block over the body; the fence outruns any backticks in it, so it can't close early. */
export function unreadHeaderMarkdown(source: string, body: string): string {
  const fence = "`".repeat(Math.max(3, ...(source.match(/`+/g) ?? []).map((run) => run.length + 1)));
  return `${fence}yaml\n${source}\n${fence}\n\n${body}`;
}
