export const FILE_PREVIEW_SVG_PREVIEW_BYTES = 1024 * 1024;
export const FILE_PREVIEW_HTML_PREVIEW_BYTES = 2 * 1024 * 1024;
export const FILE_PREVIEW_SVG_MAX_NODES = 2000;

export type StaticPreviewSafety = { ok: true } | { ok: false; reason: string };

const SVG_FORBIDDEN_ELEMENTS = new Set([
  "script",
  "foreignobject",
  "iframe",
  "frame",
  "frameset",
  "object",
  "embed",
  "applet",
  "audio",
  "video",
  "a",
  "meta",
  "base",
  "link",
  "form",
  "input",
  "button",
  "textarea",
  "select",
  "animate",
  "animatemotion",
  "animatetransform",
  "set",
  "handler",
  "listener",
  "image",
  "feimage",
]);

const HTML_FORBIDDEN_ELEMENTS = new Set([
  "script",
  "iframe",
  "frame",
  "frameset",
  "object",
  "embed",
  "applet",
  "portal",
  "base",
  "link",
  "form",
  "input",
  "button",
  "textarea",
  "select",
  "audio",
  "video",
  "source",
  "track",
  "img",
  "picture",
  "canvas",
  "svg",
  "math",
  "marquee",
]);

const URL_BEARING_ATTRS = new Set([
  "href",
  "xlink:href",
  "src",
  "srcdoc",
  "srcset",
  "action",
  "formaction",
  "poster",
  "cite",
  "data",
  "ping",
  "background",
  "longdesc",
  "usemap",
]);

const SAFE_SVG_XMLNS = new Set([
  "http://www.w3.org/2000/svg",
  "http://www.w3.org/1999/xlink",
  "http://www.w3.org/XML/1998/namespace",
]);

const BRIDGE_PATTERN = /\b(?:ReactNativeWebView|webkit\.messageHandlers|postMessage)\b/i;

function decodeHtmlEntities(input: string): string {
  return input.replace(/&(?:#x([0-9a-fA-F]+)|#([0-9]+)|([a-zA-Z]+));/g, (whole, hex: string | undefined, dec: string | undefined, named: string | undefined) => {
    if (hex !== undefined) {
      const code = Number.parseInt(hex, 16);
      return Number.isFinite(code) && code > 0 && code <= 0x10ffff && (code < 0xd800 || code > 0xdfff)
        ? String.fromCodePoint(code)
        : whole;
    }
    if (dec !== undefined) {
      const code = Number.parseInt(dec, 10);
      return Number.isFinite(code) && code > 0 && code <= 0x10ffff && (code < 0xd800 || code > 0xdfff)
        ? String.fromCodePoint(code)
        : whole;
    }
    switch (named?.toLowerCase()) {
      case "lt": return "<";
      case "gt": return ">";
      case "amp": return "&";
      case "quot": return '"';
      case "apos": return "'";
      case "nbsp": return " ";
      case "mdash": return "\u2014";
      case "ndash": return "\u2013";
      case "hellip": return "\u2026";
      case "copy": return "\u00a9";
      case "middot": return "\u00b7";
      default: return whole;
    }
  });
}

function normalizeForSafety(value: string): string {
  return decodeHtmlEntities(value).replace(/[\u0000-\u001f\u007f]+/g, "").trim();
}

function hasUnsafeCss(css: string): string | undefined {
  const cleaned = css.replace(/\/\*[\s\S]*?\*\//g, "");
  const normalized = normalizeForSafety(cleaned).toLowerCase();
  if (/@import\b/.test(normalized)) return "CSS @import rules are blocked";
  if (/expression\s*\(/.test(normalized)) return "CSS expression() is blocked";
  if (/behavior\s*:/.test(normalized)) return "CSS behavior rules are blocked";
  if (/-moz-binding\s*:/.test(normalized)) return "CSS bindings are blocked";
  if (/javascript\s*:|vbscript\s*:|data\s*:/.test(normalized)) return "unsafe CSS URI scheme is blocked";
  for (let at = normalized.indexOf("url("); at >= 0; at = normalized.indexOf("url(", at + 4)) {
    const rest = normalized.slice(at + 4).trimStart().replace(/^['"]+/, "");
    if (!rest.startsWith("#")) return "external or local CSS url() resources are blocked";
  }
  return undefined;
}

function hasUnsafeScheme(value: string): boolean {
  const normalized = normalizeForSafety(value).toLowerCase();
  if (!normalized) return false;
  if (normalized.startsWith("//")) return true;
  return /^[a-z][a-z0-9+.-]*:/.test(normalized);
}

type ScannedAttr = { name: string; value: string };
type ScannedToken =
  | { kind: "open"; tag: string; attrs: ScannedAttr[]; selfClosing: boolean }
  | { kind: "close"; tag: string }
  | { kind: "text"; text: string }
  | { kind: "doctype"; raw: string }
  | { kind: "pi"; raw: string };

function scanMarkup(source: string): ScannedToken[] {
  const tokens: ScannedToken[] = [];
  let index = 0;
  const len = source.length;
  while (index < len) {
    const lt = source.indexOf("<", index);
    if (lt < 0) {
      tokens.push({ kind: "text", text: source.slice(index) });
      break;
    }
    if (lt > index) {
      tokens.push({ kind: "text", text: source.slice(index, lt) });
    }
    if (source.startsWith("<!--", lt)) {
      const end = source.indexOf("-->", lt + 4);
      index = end < 0 ? len : end + 3;
      continue;
    }
    if (source.startsWith("<![CDATA[", lt)) {
      const end = source.indexOf("]]>", lt + 9);
      const text = end < 0 ? source.slice(lt + 9) : source.slice(lt + 9, end);
      tokens.push({ kind: "text", text });
      index = end < 0 ? len : end + 3;
      continue;
    }
    if (source.startsWith("<?", lt)) {
      const end = source.indexOf("?>", lt + 2);
      const raw = end < 0 ? source.slice(lt) : source.slice(lt, end + 2);
      tokens.push({ kind: "pi", raw });
      index = end < 0 ? len : end + 2;
      continue;
    }
    if (source.startsWith("<!", lt)) {
      const end = source.indexOf(">", lt + 2);
      const raw = end < 0 ? source.slice(lt) : source.slice(lt, end + 1);
      tokens.push({ kind: "doctype", raw });
      index = end < 0 ? len : end + 1;
      continue;
    }
    if (source[lt + 1] === "/") {
      const end = source.indexOf(">", lt + 2);
      const tag = (end < 0 ? source.slice(lt + 2) : source.slice(lt + 2, end)).trim().toLowerCase();
      if (tag) tokens.push({ kind: "close", tag });
      index = end < 0 ? len : end + 1;
      continue;
    }
    let pos = lt + 1;
    while (pos < len && /[A-Za-z0-9:_-]/.test(source[pos]!)) pos++;
    const tag = source.slice(lt + 1, pos).toLowerCase();
    if (!tag) {
      tokens.push({ kind: "text", text: "<" });
      index = lt + 1;
      continue;
    }
    const attrs: ScannedAttr[] = [];
    let selfClosing = false;
    while (pos < len) {
      while (pos < len && /\s/.test(source[pos]!)) pos++;
      if (pos >= len) break;
      if (source[pos] === ">") { pos++; break; }
      if (source[pos] === "/" && source[pos + 1] === ">") { selfClosing = true; pos += 2; break; }
      const nameStart = pos;
      while (pos < len && !/[\s=/>]/.test(source[pos]!)) pos++;
      const attrName = source.slice(nameStart, pos).toLowerCase();
      while (pos < len && /\s/.test(source[pos]!)) pos++;
      let attrValue = "";
      if (source[pos] === "=") {
        pos++;
        while (pos < len && /\s/.test(source[pos]!)) pos++;
        const quote = source[pos];
        if (quote === '"' || quote === "'") {
          pos++;
          const valStart = pos;
          const closeQuote = source.indexOf(quote, pos);
          if (closeQuote < 0) {
            attrValue = source.slice(valStart);
            pos = len;
          } else {
            attrValue = source.slice(valStart, closeQuote);
            pos = closeQuote + 1;
          }
        } else {
          const valStart = pos;
          while (pos < len && !/[\s>]/.test(source[pos]!)) pos++;
          attrValue = source.slice(valStart, pos);
        }
      }
      if (attrName) attrs.push({ name: attrName, value: attrValue });
    }
    tokens.push({ kind: "open", tag, attrs, selfClosing });
    index = pos;
    if ((tag === "script" || tag === "style") && !selfClosing) {
      const closePattern = new RegExp(`</${tag}\\s*>`, "i");
      const rest = source.slice(index);
      const match = closePattern.exec(rest);
      const rawText = match ? rest.slice(0, match.index) : rest;
      if (rawText) tokens.push({ kind: "text", text: rawText });
      if (match) {
        tokens.push({ kind: "close", tag });
        index += match.index + match[0].length;
      } else {
        index = len;
      }
    }
  }
  return tokens;
}

export function inspectSvgForPreview(source: string): StaticPreviewSafety {
  const bytes = new TextEncoder().encode(source).byteLength;
  if (bytes > FILE_PREVIEW_SVG_PREVIEW_BYTES) {
    return {
      ok: false,
      reason: `SVG is too large to render safely (file_preview_svg_preview_bytes=${FILE_PREVIEW_SVG_PREVIEW_BYTES}, asked for ${bytes}).`,
    };
  }
  if (/<!\s*(?:doctype|entity)\b/i.test(source)) {
    return { ok: false, reason: "SVG DTD or entity declarations are not allowed in preview." };
  }
  const tokens = scanMarkup(source);
  let sawSvgRoot = false;
  let openCount = 0;
  let inStyle = false;
  for (const token of tokens) {
    if (token.kind === "pi") {
      if (/<\s*svg\b/i.test(token.raw) || /xml-stylesheet/i.test(token.raw)) {
        return { ok: false, reason: "SVG processing instructions with stylesheets or embedded markup are blocked." };
      }
      continue;
    }
    if (token.kind === "doctype") {
      return { ok: false, reason: "SVG DTD declarations are not allowed in preview." };
    }
    if (token.kind === "close") {
      if (token.tag === "style") inStyle = false;
      continue;
    }
    if (token.kind === "text") {
      if (inStyle) {
        const cssIssue = hasUnsafeCss(token.text);
        if (cssIssue) return { ok: false, reason: `SVG preview blocked: ${cssIssue}.` };
      }
      continue;
    }
    openCount++;
    if (openCount > FILE_PREVIEW_SVG_MAX_NODES) {
      return {
        ok: false,
        reason: `SVG exceeds preview node limit (file_preview_svg_max_nodes=${FILE_PREVIEW_SVG_MAX_NODES}).`,
      };
    }
    if (!sawSvgRoot) {
      if (token.tag !== "svg") {
        return { ok: false, reason: "SVG preview requires an <svg> root element." };
      }
      sawSvgRoot = true;
    }
    if (token.tag === "style") {
      inStyle = !token.selfClosing;
      continue;
    }
    if (SVG_FORBIDDEN_ELEMENTS.has(token.tag)) {
      return { ok: false, reason: `SVG preview blocked: <${token.tag}> elements are not allowed.` };
    }
    for (const attr of token.attrs) {
      const attrName = attr.name.toLowerCase();
      const value = normalizeForSafety(attr.value);
      if (attrName.startsWith("on")) {
        return { ok: false, reason: `SVG preview blocked: event handler ${attrName} is not allowed.` };
      }
      if (attrName === "xmlns" || attrName.startsWith("xmlns:")) {
        if (!SAFE_SVG_XMLNS.has(value)) {
          return { ok: false, reason: `SVG preview blocked: unsupported XML namespace ${attrName}.` };
        }
        continue;
      }
      if (attrName === "style") {
        const cssIssue = hasUnsafeCss(value);
        if (cssIssue) return { ok: false, reason: `SVG preview blocked: ${cssIssue}.` };
      }
      if (URL_BEARING_ATTRS.has(attrName)) {
        if (value && !value.startsWith("#")) {
          return { ok: false, reason: `SVG preview blocked: external or local reference in ${attrName}.` };
        }
      } else if (hasUnsafeScheme(value)) {
        return { ok: false, reason: `SVG preview blocked: external or active URI in ${attrName}.` };
      }
      const cssUrlIssue = hasUnsafeCss(value);
      if (cssUrlIssue) return { ok: false, reason: `SVG preview blocked: ${cssUrlIssue}.` };
    }
  }
  if (!sawSvgRoot) {
    return { ok: false, reason: "SVG preview requires an <svg> root element." };
  }
  return { ok: true };
}

export function inspectHtmlForPreview(source: string): StaticPreviewSafety {
  const bytes = new TextEncoder().encode(source).byteLength;
  if (bytes > FILE_PREVIEW_HTML_PREVIEW_BYTES) {
    return {
      ok: false,
      reason: `HTML is too large to render safely (file_preview_html_preview_bytes=${FILE_PREVIEW_HTML_PREVIEW_BYTES}, asked for ${bytes}).`,
    };
  }
  if (/<!\s*entity\b/i.test(source) || /<!\s*doctype[^>]*\[/i.test(source)) {
    return { ok: false, reason: "HTML preview blocked: DTD entity declarations are not allowed." };
  }
  const tokens = scanMarkup(source);
  let inStyle = false;
  for (const token of tokens) {
    if (token.kind === "doctype") {
      if (!/^<!\s*doctype\s+html(?:\s[^[\]>]*)?>$/i.test(token.raw.trim())) {
        return { ok: false, reason: "HTML preview blocked: unsupported document type declaration." };
      }
      continue;
    }
    if (token.kind === "pi") {
      return { ok: false, reason: "HTML preview blocked: processing instructions are not allowed." };
    }
    if (token.kind === "close") {
      if (token.tag === "style") inStyle = false;
      continue;
    }
    if (token.kind === "text") {
      if (inStyle) {
        const cssIssue = hasUnsafeCss(token.text);
        if (cssIssue) return { ok: false, reason: `HTML preview blocked: ${cssIssue}.` };
      }
      continue;
    }
    if (token.tag === "style") {
      inStyle = !token.selfClosing;
      continue;
    }
    if (HTML_FORBIDDEN_ELEMENTS.has(token.tag)) {
      return { ok: false, reason: `HTML preview blocked: <${token.tag}> elements are not allowed.` };
    }
    if (token.tag === "meta") {
      for (const attr of token.attrs) {
        if (attr.name === "http-equiv") {
          return { ok: false, reason: "HTML preview blocked: <meta http-equiv> directives are not allowed." };
        }
      }
    }
    for (const attr of token.attrs) {
      const attrName = attr.name.toLowerCase();
      const value = normalizeForSafety(attr.value);
      if (attrName.startsWith("on")) {
        return { ok: false, reason: `HTML preview blocked: event handler ${attrName} is not allowed.` };
      }
      if (BRIDGE_PATTERN.test(value)) {
        return { ok: false, reason: "HTML preview blocked: app bridge references are not allowed." };
      }
      if (attrName === "style") {
        const cssIssue = hasUnsafeCss(value);
        if (cssIssue) return { ok: false, reason: `HTML preview blocked: ${cssIssue}.` };
      }
      if (URL_BEARING_ATTRS.has(attrName)) {
        if (value && !value.startsWith("#")) {
          return { ok: false, reason: `HTML preview blocked: navigation or external/local resource in ${attrName}.` };
        }
      } else if (hasUnsafeScheme(value)) {
        return { ok: false, reason: `HTML preview blocked: external or active URI in ${attrName}.` };
      }
    }
  }
  return { ok: true };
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

export type StaticHtmlDocument = {
  title?: string;
  blocks: StaticHtmlBlock[];
};

const VOID_HTML_TAGS = new Set(["br", "hr", "meta", "wbr", "col"]);
const BLOCK_TAGS = new Set([
  "h1", "h2", "h3", "h4", "h5", "h6", "p", "div", "section", "article", "main",
  "header", "footer", "aside", "nav", "figure", "figcaption", "details", "summary",
  "blockquote", "pre", "ul", "ol", "li", "table", "thead", "tbody", "tfoot", "tr", "th", "td",
  "dl", "dt", "dd", "hr",
]);

type InlineMarks = {
  bold: boolean;
  italic: boolean;
  code: boolean;
  strike: boolean;
  underline: boolean;
  mark: boolean;
};

function collapseInlineWhitespace(text: string): string {
  return text.replace(/\s+/g, " ");
}

function pushRun(runs: StaticHtmlInline[], text: string, marks: InlineMarks) {
  if (!text) return;
  const run: StaticHtmlInline = {
    text,
    ...(marks.bold ? { bold: true } : {}),
    ...(marks.italic ? { italic: true } : {}),
    ...(marks.code ? { code: true } : {}),
    ...(marks.strike ? { strike: true } : {}),
    ...(marks.underline ? { underline: true } : {}),
    ...(marks.mark ? { mark: true } : {}),
  };
  const previous = runs[runs.length - 1];
  if (
    previous &&
    !!previous.bold === !!run.bold &&
    !!previous.italic === !!run.italic &&
    !!previous.code === !!run.code &&
    !!previous.strike === !!run.strike &&
    !!previous.underline === !!run.underline &&
    !!previous.mark === !!run.mark
  ) {
    previous.text += run.text;
  } else {
    runs.push(run);
  }
}

function trimRuns(runs: StaticHtmlInline[]): StaticHtmlInline[] {
  const out = runs.map(run => ({ ...run }));
  while (out.length && !out[0]!.text.trim()) out.shift();
  while (out.length && !out[out.length - 1]!.text.trim()) out.pop();
  if (out.length) {
    out[0]!.text = out[0]!.text.replace(/^\s+/, "");
    out[out.length - 1]!.text = out[out.length - 1]!.text.replace(/\s+$/, "");
  }
  return out.filter(run => run.text.length > 0);
}

export function parseStaticHtml(source: string): StaticHtmlDocument {
  const tokens = scanMarkup(source);
  const blocks: StaticHtmlBlock[] = [];
  let title: string | undefined;
  let inHead = false;
  let inTitle = false;
  let inStyle = false;
  let inPre = false;
  let preBuffer = "";
  let headingLevel: 1 | 2 | 3 | 4 | 5 | 6 | undefined;
  let inQuote = false;
  let quoteBlocks: StaticHtmlBlock[] = [];
  let listOrdered: boolean | undefined;
  let listItems: StaticHtmlInline[][] = [];
  let inListItem = false;
  let inTable = false;
  let tableRows: { header: boolean; cells: string[] }[] = [];
  let currentRow: { header: boolean; cells: string[] } | undefined;
  let inCell = false;
  let cellBuffer = "";
  let currentRuns: StaticHtmlInline[] = [];
  const markStack: string[] = [];

  const currentMarks = (): InlineMarks => ({
    bold: markStack.includes("strong") || markStack.includes("b") || markStack.includes("dt") || markStack.includes("summary"),
    italic: markStack.includes("em") || markStack.includes("i") || markStack.includes("cite"),
    code: markStack.includes("code") || markStack.includes("kbd") || markStack.includes("samp"),
    strike: markStack.includes("s") || markStack.includes("del"),
    underline: markStack.includes("u"),
    mark: markStack.includes("mark"),
  });

  const emitBlock = (block: StaticHtmlBlock) => {
    if (inQuote) quoteBlocks.push(block);
    else blocks.push(block);
  };

  const flushParagraph = () => {
    const cleaned = trimRuns(currentRuns);
    currentRuns = [];
    if (!cleaned.length) return;
    if (headingLevel) {
      emitBlock({ kind: "heading", level: headingLevel, runs: cleaned });
      headingLevel = undefined;
    } else if (inListItem) {
      listItems.push(cleaned);
    } else {
      emitBlock({ kind: "paragraph", runs: cleaned });
    }
  };

  const flushList = () => {
    if (inListItem) {
      flushParagraph();
      inListItem = false;
    }
    if (listOrdered !== undefined && listItems.length) {
      emitBlock({ kind: "list", ordered: listOrdered, items: listItems });
    }
    listOrdered = undefined;
    listItems = [];
  };

  const flushTable = () => {
    if (inCell && currentRow) {
      currentRow.cells.push(collapseInlineWhitespace(decodeHtmlEntities(cellBuffer)).trim());
      cellBuffer = "";
      inCell = false;
    }
    if (currentRow && currentRow.cells.length) {
      tableRows.push(currentRow);
      currentRow = undefined;
    }
    if (tableRows.length) {
      emitBlock({ kind: "table", rows: tableRows });
    }
    tableRows = [];
    inTable = false;
  };

  for (const token of tokens) {
    if (token.kind === "doctype" || token.kind === "pi") continue;
    if (token.kind === "text") {
      if (inStyle) continue;
      if (inTitle) {
        const text = collapseInlineWhitespace(decodeHtmlEntities(token.text)).trim();
        if (text) title = title ? `${title} ${text}` : text;
        continue;
      }
      if (inHead) continue;
      if (inPre) {
        preBuffer += decodeHtmlEntities(token.text);
        continue;
      }
      if (inCell) {
        cellBuffer += token.text;
        continue;
      }
      const text = collapseInlineWhitespace(decodeHtmlEntities(token.text));
      if (text.trim() || currentRuns.length) {
        pushRun(currentRuns, text, currentMarks());
      }
      continue;
    }
    if (token.kind === "open") {
      const tag = token.tag;
      if (tag === "head") { inHead = !token.selfClosing; continue; }
      if (tag === "body") { inHead = false; continue; }
      if (tag === "title") { inTitle = !token.selfClosing; continue; }
      if (tag === "style") { inStyle = !token.selfClosing; continue; }
      if (inHead) continue;
      if (tag === "br") {
        if (inPre) preBuffer += "\n";
        else if (inCell) cellBuffer += "\n";
        else pushRun(currentRuns, "\n", currentMarks());
        continue;
      }
      if (tag === "hr") {
        flushParagraph();
        flushList();
        emitBlock({ kind: "rule" });
        continue;
      }
      if (tag === "pre") {
        flushParagraph();
        flushList();
        inPre = !token.selfClosing;
        preBuffer = "";
        continue;
      }
      if (tag === "blockquote") {
        flushParagraph();
        flushList();
        inQuote = !token.selfClosing;
        quoteBlocks = [];
        continue;
      }
      if (tag === "ul" || tag === "ol") {
        flushParagraph();
        flushList();
        listOrdered = tag === "ol";
        listItems = [];
        continue;
      }
      if (tag === "li") {
        if (inListItem) flushParagraph();
        inListItem = true;
        currentRuns = [];
        continue;
      }
      if (tag === "table") {
        flushParagraph();
        flushList();
        inTable = true;
        tableRows = [];
        continue;
      }
      if (tag === "tr" && inTable) {
        if (currentRow && currentRow.cells.length) tableRows.push(currentRow);
        currentRow = { header: false, cells: [] };
        continue;
      }
      if ((tag === "th" || tag === "td") && inTable) {
        if (!currentRow) currentRow = { header: tag === "th", cells: [] };
        if (tag === "th") currentRow.header = true;
        inCell = true;
        cellBuffer = "";
        continue;
      }
      if (/^h[1-6]$/.test(tag)) {
        flushParagraph();
        flushList();
        headingLevel = Number(tag[1]) as 1 | 2 | 3 | 4 | 5 | 6;
        continue;
      }
      if (BLOCK_TAGS.has(tag)) {
        flushParagraph();
      }
      if (!VOID_HTML_TAGS.has(tag) && !token.selfClosing && ["strong", "b", "em", "i", "code", "kbd", "samp", "s", "del", "u", "mark", "cite", "dt", "summary"].includes(tag)) {
        markStack.push(tag);
      }
      continue;
    }
    const tag = token.tag;
    if (tag === "head") { inHead = false; continue; }
    if (tag === "title") { inTitle = false; continue; }
    if (tag === "style") { inStyle = false; continue; }
    if (inHead) continue;
    if (tag === "pre") {
      if (inPre) {
        const text = preBuffer.replace(/^\n/, "").replace(/\n$/, "");
        emitBlock({ kind: "code", text });
        preBuffer = "";
        inPre = false;
      }
      continue;
    }
    if (tag === "blockquote") {
      flushParagraph();
      flushList();
      if (inQuote) {
        inQuote = false;
        if (quoteBlocks.length) blocks.push({ kind: "quote", blocks: quoteBlocks });
        quoteBlocks = [];
      }
      continue;
    }
    if (tag === "li") {
      if (inListItem) {
        flushParagraph();
        inListItem = false;
      }
      continue;
    }
    if (tag === "ul" || tag === "ol") {
      flushList();
      continue;
    }
    if ((tag === "th" || tag === "td") && inTable) {
      if (inCell && currentRow) {
        currentRow.cells.push(collapseInlineWhitespace(decodeHtmlEntities(cellBuffer)).trim());
      }
      cellBuffer = "";
      inCell = false;
      continue;
    }
    if (tag === "tr" && inTable) {
      if (currentRow && currentRow.cells.length) tableRows.push(currentRow);
      currentRow = undefined;
      continue;
    }
    if (tag === "table") {
      flushTable();
      continue;
    }
    if (/^h[1-6]$/.test(tag) || BLOCK_TAGS.has(tag)) {
      flushParagraph();
    }
    const idx = markStack.lastIndexOf(tag);
    if (idx >= 0) markStack.splice(idx, 1);
  }
  flushParagraph();
  flushList();
  flushTable();
  if (inQuote && quoteBlocks.length) {
    blocks.push({ kind: "quote", blocks: quoteBlocks });
  }
  return { ...(title ? { title } : {}), blocks };
}
