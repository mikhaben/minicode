import { decodeSvgEntities } from "./visuals";

export const FILE_PREVIEW_SVG_PREVIEW_BYTES = 1024 * 1024;
export const FILE_PREVIEW_HTML_PREVIEW_BYTES = 2 * 1024 * 1024;
export const FILE_PREVIEW_SVG_MAX_NODES = 2000;

export type StaticPreviewSafety = { ok: true } | { ok: false; reason: string };

const SVG_FORBIDDEN = new Set(
  "script foreignobject iframe frame frameset object embed applet audio video a meta base link form input button textarea select animate animatemotion animatetransform set handler listener image feimage".split(" "),
);
const HTML_FORBIDDEN = new Set(
  "script iframe frame frameset object embed applet portal base link form input button textarea select audio video source track img picture canvas svg math marquee".split(" "),
);
const URL_ATTRS = new Set(
  "href xlink:href src srcdoc srcset action formaction poster cite data ping background longdesc usemap".split(" "),
);
const SAFE_SVG_XMLNS = new Set([
  "http://www.w3.org/2000/svg",
  "http://www.w3.org/1999/xlink",
  "http://www.w3.org/XML/1998/namespace",
]);
const EXTRA_ENTITIES: Readonly<Record<string, string>> = {
  nbsp: " ",
  mdash: "\u2014",
  ndash: "\u2013",
  hellip: "\u2026",
  copy: "\u00a9",
  middot: "\u00b7",
};
const BRIDGE_PATTERN = /\b(?:ReactNativeWebView|webkit\.messageHandlers|postMessage)\b/i;

function decodeEntities(input: string): string {
  return input.replace(/&(?:#x[0-9a-fA-F]+|#[0-9]+|[a-zA-Z]+);/g, entity => {
    const basic = decodeSvgEntities(entity);
    if (basic !== null) return basic;
    return EXTRA_ENTITIES[entity.slice(1, -1).toLowerCase()] ?? entity;
  });
}

function normalize(value: string): string {
  return decodeEntities(value).replace(/[\u0000-\u001f\u007f]+/g, "").trim();
}

function cssIssue(css: string): string | undefined {
  const norm = normalize(css.replace(/\/\*[\s\S]*?\*\//g, "")).toLowerCase();
  if (/@import\b/.test(norm)) return "CSS @import rules are blocked";
  if (/expression\s*\(|behavior\s*:|-moz-binding\s*:/.test(norm)) return "active CSS rules are blocked";
  if (/javascript\s*:|vbscript\s*:|data\s*:/.test(norm)) return "unsafe CSS URI scheme is blocked";
  for (let at = norm.indexOf("url("); at >= 0; at = norm.indexOf("url(", at + 4)) {
    if (!norm.slice(at + 4).trimStart().replace(/^['"]+/, "").startsWith("#")) {
      return "external or local CSS url() resources are blocked";
    }
  }
  return undefined;
}

function hasScheme(value: string): boolean {
  const norm = normalize(value).toLowerCase();
  return !!norm && (norm.startsWith("//") || /^[a-z][a-z0-9+.-]*:/.test(norm));
}

type Token =
  | { k: "o"; tag: string; attrs: [string, string][]; self: boolean }
  | { k: "c"; tag: string }
  | { k: "t"; text: string }
  | { k: "d"; raw: string }
  | { k: "p"; raw: string };

function scan(source: string): Token[] {
  const out: Token[] = [];
  let i = 0;
  const n = source.length;
  while (i < n) {
    const lt = source.indexOf("<", i);
    if (lt < 0) { out.push({ k: "t", text: source.slice(i) }); break; }
    if (lt > i) out.push({ k: "t", text: source.slice(i, lt) });
    if (source.startsWith("<!--", lt)) {
      const end = source.indexOf("-->", lt + 4);
      i = end < 0 ? n : end + 3;
      continue;
    }
    if (source.startsWith("<![CDATA[", lt)) {
      const end = source.indexOf("]]>", lt + 9);
      out.push({ k: "t", text: end < 0 ? source.slice(lt + 9) : source.slice(lt + 9, end) });
      i = end < 0 ? n : end + 3;
      continue;
    }
    if (source.startsWith("<?", lt) || source.startsWith("<!", lt)) {
      const pi = source[lt + 1] === "?";
      const end = source.indexOf(pi ? "?>" : ">", lt + 2);
      const step = pi ? 2 : 1;
      out.push({ k: pi ? "p" : "d", raw: end < 0 ? source.slice(lt) : source.slice(lt, end + step) });
      i = end < 0 ? n : end + step;
      continue;
    }
    if (source[lt + 1] === "/") {
      const end = source.indexOf(">", lt + 2);
      const tag = (end < 0 ? source.slice(lt + 2) : source.slice(lt + 2, end)).trim().toLowerCase();
      if (tag) out.push({ k: "c", tag });
      i = end < 0 ? n : end + 1;
      continue;
    }
    let pos = lt + 1;
    while (pos < n && /[A-Za-z0-9:_-]/.test(source[pos]!)) pos++;
    const tag = source.slice(lt + 1, pos).toLowerCase();
    if (!tag) { out.push({ k: "t", text: "<" }); i = lt + 1; continue; }
    const attrs: [string, string][] = [];
    let self = false;
    while (pos < n) {
      while (pos < n && /\s/.test(source[pos]!)) pos++;
      if (pos >= n) break;
      if (source[pos] === ">") { pos++; break; }
      if (source[pos] === "/" && source[pos + 1] === ">") { self = true; pos += 2; break; }
      const ns = pos;
      while (pos < n && !/[\s=/>]/.test(source[pos]!)) pos++;
      const name = source.slice(ns, pos).toLowerCase();
      while (pos < n && /\s/.test(source[pos]!)) pos++;
      let val = "";
      if (source[pos] === "=") {
        pos++;
        while (pos < n && /\s/.test(source[pos]!)) pos++;
        const q = source[pos];
        if (q === '"' || q === "'") {
          pos++;
          const close = source.indexOf(q, pos);
          val = close < 0 ? source.slice(pos) : source.slice(pos, close);
          pos = close < 0 ? n : close + 1;
        } else {
          const vs = pos;
          while (pos < n && !/[\s>]/.test(source[pos]!)) pos++;
          val = source.slice(vs, pos);
        }
      }
      if (name) attrs.push([name, val]);
    }
    out.push({ k: "o", tag, attrs, self });
    i = pos;
    if ((tag === "script" || tag === "style") && !self) {
      const m = new RegExp(`</${tag}\\s*>`, "i").exec(source.slice(i));
      const raw = m ? source.slice(i, i + m.index) : source.slice(i);
      if (raw) out.push({ k: "t", text: raw });
      if (m) { out.push({ k: "c", tag }); i += m.index + m[0].length; }
      else i = n;
    }
  }
  return out;
}

function inspectMarkup(source: string, mode: "svg" | "html"): StaticPreviewSafety {
  const isSvg = mode === "svg";
  const label = isSvg ? "SVG" : "HTML";
  const limit = isSvg ? FILE_PREVIEW_SVG_PREVIEW_BYTES : FILE_PREVIEW_HTML_PREVIEW_BYTES;
  const limitName = isSvg ? "file_preview_svg_preview_bytes" : "file_preview_html_preview_bytes";
  const bytes = new TextEncoder().encode(source).byteLength;
  if (bytes > limit) {
    return { ok: false, reason: `${label} is too large to render safely (${limitName}=${limit}, asked for ${bytes}).` };
  }
  if (isSvg ? /<!\s*(?:doctype|entity)\b/i.test(source) : /<!\s*entity\b/i.test(source) || /<!\s*doctype[^>]*\[/i.test(source)) {
    return { ok: false, reason: `${label} preview blocked: DTD or entity declarations are not allowed.` };
  }
  const forbidden = isSvg ? SVG_FORBIDDEN : HTML_FORBIDDEN;
  const block = (detail: string): StaticPreviewSafety => ({ ok: false, reason: `${label} preview blocked: ${detail}.` });
  let sawSvg = false;
  let nodes = 0;
  let inStyle = false;
  for (const tok of scan(source)) {
    if (tok.k === "p") {
      if (!isSvg || /<\s*svg\b|xml-stylesheet/i.test(tok.raw)) return block("processing instructions are not allowed");
      continue;
    }
    if (tok.k === "d") {
      if (isSvg || !/^<!\s*doctype\s+html(?:\s[^[\]>]*)?>$/i.test(tok.raw.trim())) return block("unsupported document type declaration");
      continue;
    }
    if (tok.k === "c") { if (tok.tag === "style") inStyle = false; continue; }
    if (tok.k === "t") {
      if (inStyle) { const err = cssIssue(tok.text); if (err) return block(err); }
      continue;
    }
    if (isSvg) {
      if (++nodes > FILE_PREVIEW_SVG_MAX_NODES) {
        return { ok: false, reason: `SVG exceeds preview node limit (file_preview_svg_max_nodes=${FILE_PREVIEW_SVG_MAX_NODES}).` };
      }
      if (!sawSvg) {
        if (tok.tag !== "svg") return { ok: false, reason: "SVG preview requires an <svg> root element." };
        sawSvg = true;
      }
    }
    if (tok.tag === "style") { inStyle = !tok.self; continue; }
    if (forbidden.has(tok.tag)) return block(`<${tok.tag}> elements are not allowed`);
    for (const [name, raw] of tok.attrs) {
      const value = normalize(raw);
      if (name.startsWith("on")) return block(`event handler ${name} is not allowed`);
      if (!isSvg && tok.tag === "meta" && name === "http-equiv") return block("<meta http-equiv> directives are not allowed");
      if (!isSvg && BRIDGE_PATTERN.test(value)) return block("app bridge references are not allowed");
      if (isSvg && (name === "xmlns" || name.startsWith("xmlns:"))) {
        if (!SAFE_SVG_XMLNS.has(value)) return block(`unsupported XML namespace ${name}`);
        continue;
      }
      if (URL_ATTRS.has(name)) {
        if (value && !value.startsWith("#")) return block(`external or local reference in ${name}`);
      } else if (hasScheme(value)) {
        return block(`external or active URI in ${name}`);
      }
      if (name === "style" || isSvg) {
        const err = cssIssue(value);
        if (err) return block(err);
      }
    }
  }
  if (isSvg && !sawSvg) return { ok: false, reason: "SVG preview requires an <svg> root element." };
  return { ok: true };
}

export function inspectSvgForPreview(source: string): StaticPreviewSafety {
  return inspectMarkup(source, "svg");
}

export function inspectHtmlForPreview(source: string): StaticPreviewSafety {
  return inspectMarkup(source, "html");
}

export type StaticHtmlInline = {
  text: string;
  bold?: boolean;
  italic?: boolean;
  code?: boolean;
  strike?: boolean;
  underline?: boolean;
  mark?: boolean;
};

export type StaticHtmlBlock =
  | { kind: "heading"; level: 1 | 2 | 3 | 4 | 5 | 6; runs: StaticHtmlInline[] }
  | { kind: "paragraph"; runs: StaticHtmlInline[] }
  | { kind: "quote"; blocks: StaticHtmlBlock[] }
  | { kind: "code"; text: string }
  | { kind: "list"; ordered: boolean; items: StaticHtmlInline[][] }
  | { kind: "table"; rows: { header: boolean; cells: string[] }[] }
  | { kind: "rule" };

export type StaticHtmlDocument = { title?: string; blocks: StaticHtmlBlock[] };

const BLOCK_TAGS = new Set("h1 h2 h3 h4 h5 h6 p div section article main header footer aside nav figure figcaption details summary blockquote pre ul ol li table thead tbody tfoot tr th td dl dt dd hr".split(" "));
const MARK_MAP: Readonly<Record<string, keyof Omit<StaticHtmlInline, "text">>> = {
  strong: "bold", b: "bold", dt: "bold", summary: "bold",
  em: "italic", i: "italic", cite: "italic",
  code: "code", kbd: "code", samp: "code",
  s: "strike", del: "strike", u: "underline", mark: "mark",
};

function collapse(text: string): string {
  return text.replace(/\s+/g, " ");
}

function trimRuns(runs: StaticHtmlInline[]): StaticHtmlInline[] {
  const out = runs.map(r => ({ ...r }));
  while (out.length && !out[0]!.text.trim()) out.shift();
  while (out.length && !out[out.length - 1]!.text.trim()) out.pop();
  if (out.length) {
    out[0]!.text = out[0]!.text.replace(/^\s+/, "");
    out[out.length - 1]!.text = out[out.length - 1]!.text.replace(/\s+$/, "");
  }
  return out.filter(r => r.text.length > 0);
}

export function parseStaticHtml(source: string): StaticHtmlDocument {
  const blocks: StaticHtmlBlock[] = [];
  let title: string | undefined;
  let inHead = false, inTitle = false, inStyle = false, inPre = false, inQuote = false, inLi = false, inTable = false, inCell = false;
  let pre = "", cell = "";
  let heading: 1 | 2 | 3 | 4 | 5 | 6 | undefined;
  let listOrdered: boolean | undefined;
  let quoteBlocks: StaticHtmlBlock[] = [], listItems: StaticHtmlInline[][] = [], runs: StaticHtmlInline[] = [];
  let rows: { header: boolean; cells: string[] }[] = [];
  let row: { header: boolean; cells: string[] } | undefined;
  const marks: string[] = [];

  const emit = (b: StaticHtmlBlock) => (inQuote ? quoteBlocks : blocks).push(b);
  const pushText = (text: string) => {
    if (!text) return;
    const run: StaticHtmlInline = { text };
    for (const tag of marks) { const key = MARK_MAP[tag]; if (key) run[key] = true; }
    const prev = runs[runs.length - 1];
    if (prev && prev.bold === run.bold && prev.italic === run.italic && prev.code === run.code && prev.strike === run.strike && prev.underline === run.underline && prev.mark === run.mark) {
      prev.text += text;
    } else runs.push(run);
  };
  const flushPara = () => {
    const cleaned = trimRuns(runs);
    runs = [];
    if (!cleaned.length) return;
    if (heading) { emit({ kind: "heading", level: heading, runs: cleaned }); heading = undefined; }
    else if (inLi) listItems.push(cleaned);
    else emit({ kind: "paragraph", runs: cleaned });
  };
  const flushList = () => {
    if (inLi) { flushPara(); inLi = false; }
    if (listOrdered !== undefined && listItems.length) emit({ kind: "list", ordered: listOrdered, items: listItems });
    listOrdered = undefined;
    listItems = [];
  };
  const flushCell = () => {
    if (inCell && row) row.cells.push(collapse(decodeEntities(cell)).trim());
    cell = "";
    inCell = false;
  };
  const flushTable = () => {
    flushCell();
    if (row?.cells.length) rows.push(row);
    row = undefined;
    if (rows.length) emit({ kind: "table", rows });
    rows = [];
    inTable = false;
  };

  for (const tok of scan(source)) {
    if (tok.k === "d" || tok.k === "p") continue;
    if (tok.k === "t") {
      if (inStyle) continue;
      if (inTitle) { const t = collapse(decodeEntities(tok.text)).trim(); if (t) title = title ? `${title} ${t}` : t; continue; }
      if (inHead) continue;
      if (inPre) { pre += decodeEntities(tok.text); continue; }
      if (inCell) { cell += tok.text; continue; }
      const text = collapse(decodeEntities(tok.text));
      if (text.trim() || runs.length) pushText(text);
      continue;
    }
    const { tag } = tok;
    if (tok.k === "o") {
      if (tag === "head") { inHead = !tok.self; continue; }
      if (tag === "body") { inHead = false; continue; }
      if (tag === "title") { inTitle = !tok.self; continue; }
      if (tag === "style") { inStyle = !tok.self; continue; }
      if (inHead) continue;
      if (tag === "br") { if (inPre) pre += "\n"; else if (inCell) cell += "\n"; else pushText("\n"); continue; }
      if (tag === "hr") { flushPara(); flushList(); emit({ kind: "rule" }); continue; }
      if (tag === "pre") { flushPara(); flushList(); inPre = !tok.self; pre = ""; continue; }
      if (tag === "blockquote") { flushPara(); flushList(); inQuote = !tok.self; quoteBlocks = []; continue; }
      if (tag === "ul" || tag === "ol") { flushPara(); flushList(); listOrdered = tag === "ol"; listItems = []; continue; }
      if (tag === "li") { if (inLi) flushPara(); inLi = true; runs = []; continue; }
      if (tag === "table") { flushPara(); flushList(); inTable = true; rows = []; continue; }
      if (tag === "tr" && inTable) { if (row?.cells.length) rows.push(row); row = { header: false, cells: [] }; continue; }
      if ((tag === "th" || tag === "td") && inTable) { row ??= { header: false, cells: [] }; if (tag === "th") row.header = true; inCell = true; cell = ""; continue; }
      if (/^h[1-6]$/.test(tag)) { flushPara(); flushList(); heading = Number(tag[1]) as 1 | 2 | 3 | 4 | 5 | 6; continue; }
      if (BLOCK_TAGS.has(tag)) flushPara();
      if (!tok.self && MARK_MAP[tag]) marks.push(tag);
      continue;
    }
    if (tag === "head") { inHead = false; continue; }
    if (tag === "title") { inTitle = false; continue; }
    if (tag === "style") { inStyle = false; continue; }
    if (inHead) continue;
    if (tag === "pre" && inPre) { emit({ kind: "code", text: pre.replace(/^\n|\n$/g, "") }); pre = ""; inPre = false; continue; }
    if (tag === "blockquote" && inQuote) { flushPara(); flushList(); inQuote = false; if (quoteBlocks.length) blocks.push({ kind: "quote", blocks: quoteBlocks }); quoteBlocks = []; continue; }
    if (tag === "li" && inLi) { flushPara(); inLi = false; continue; }
    if (tag === "ul" || tag === "ol") { flushList(); continue; }
    if ((tag === "th" || tag === "td") && inTable) { flushCell(); continue; }
    if (tag === "tr" && inTable) { if (row?.cells.length) rows.push(row); row = undefined; continue; }
    if (tag === "table") { flushTable(); continue; }
    if (BLOCK_TAGS.has(tag)) flushPara();
    const idx = marks.lastIndexOf(tag);
    if (idx >= 0) marks.splice(idx, 1);
  }
  flushPara();
  flushList();
  flushTable();
  if (inQuote && quoteBlocks.length) blocks.push({ kind: "quote", blocks: quoteBlocks });
  return { ...(title ? { title } : {}), blocks };
}
