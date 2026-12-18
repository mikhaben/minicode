import { createHash } from "node:crypto";
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join, relative, resolve, sep } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import providerFolders from "./provider-folders.cjs";

const repository = resolve(dirname(fileURLToPath(import.meta.url)), "..");

export const SCANNED_ROOTS = ["desktop/crates", "desktop/apps"];
export const THEME_CRATE = "desktop/crates/theme/";
export const LINE_LIMIT = 1000;
export const NAMED_HOME = "desktop/crates/ui/src/a11y.rs";
export const TAB_STOP_HOMES = [
  "desktop/crates/ui/src/focus.rs",
  "desktop/crates/ui/src/field.rs",
  "desktop/crates/ui/src/shortcut_field.rs",
  "desktop/crates/ui/src/controls/slider.rs",
  "desktop/crates/terminal/src/element.rs",
];
export const RAW_TAB_STOP_MESSAGE = "raw tab stop, which GPUI focuses on a mouse press where WebKit leaves a button's focus alone; make the control with minicode_ui::focus::ButtonStop::button_stop, Reachable::reachable, or a ButtonFocus from minicode_ui::focus::tab_stop tracked with TracksButton::track_button";
export const FONT_HOME = "desktop/crates/ui/src/font.rs";
export const FAMILY_LITERAL_MESSAGE = "font family named by a string literal; GPUI matches families literally on Linux and a missing one falls back to a proportional sans, so take the family from minicode_ui::font (mono_family, installed_terminal_font), which picks an installed one";
export const BARE_LABEL_MESSAGE = "bare .aria_label(, which GPUI drops from the accessibility tree without a role; name the control with minicode_ui::a11y::Named::named(role, label)";
export const TYPE_SCALE_HOME = "desktop/crates/ui/src/type_scale.rs";
export const TYPE_SCALE_ROOTS = ["desktop/crates/ui/", "desktop/crates/markdown/", "desktop/crates/syntax/", "desktop/crates/editor/", "desktop/apps/"];
export const FONT_SIZE_MESSAGE = "font size outside the type scale; take it from minicode_ui::type_scale with .text_step(step), a TextStep constant for a named size, and TextStep::em for a size derived from another";
export const REM_STEP_MESSAGE = "GPUI rem text step, whose line height is not Tailwind's; use .text_step with minicode_ui::type_scale's XS, SM, BASE, LG, XL, XL_2 or XL_3";
export const CLICK_CURSOR_MESSAGE = "clickable div without a pointer cursor; make it a focus stop with minicode_ui::focus (reachable, button_stop or track_button), which shows the pointing hand, or set .cursor_pointer(), or .cursor_default() on a surface that only dismisses";
const LIST_SCROLL_HOME = "desktop/crates/ui/src/list.rs";
const LIST_SCROLL_MESSAGE = "raw ListState scroll callback runs with its state mutably borrowed; register through minicode_ui::list::after_scroll, which defers the callback until dispatch releases the state";
const IMAGE_HOME = "desktop/crates/ui/src/photos.rs";
export const INPUT_HOME = "desktop/crates/ui/src/";
export const FRAMED_FIELD_MESSAGE = "Field framed by hand; draw it with minicode_ui::TextInput and an InputLook (minicode, minibot, or one of them with height, padding_x, radius, fill or multiline), so every input shares one frame, focus border and text centring";
export const RADIUS_HOME = "desktop/crates/theme/";
export const RADIUS_LITERAL_MESSAGE = "corner radius from a literal; take it from minicode_theme::RADIUS_DESKTOP or the app's MiniTokens (r_tail, r_xs, r_sm, r, r_lg, r_xl), or use .rounded_full() for a pill; radii under 4 pt are glyph geometry and may stay literal";
export const FORMATTER_IN_DRAW_MESSAGE = "date formatter built while drawing, which builds eight NSDateFormatters from the system locale every frame; format with the shared minicode_ui::dates::system_dates(), which builds it once per thread";
export const SCROLL_REFRESH_MESSAGE = "refresh in a scroll or wheel handler drops every cached view for the frame; notify the view that owns the scrolled content (cx.notify(owner))";
export const SCROLL_HOME = "desktop/crates/ui/src/";
export const WINDOW_REFRESH_MESSAGE = "whole-window refresh drops every cached view; notify the entity that owns the change (cx.notify()), call minicode_ui::redraw::redraw_windows for an app-wide change or redraw_next_frame for the next frame; an unavoidable call needs a counted, reasoned allowlist entry";
const REDRAW_HOME = "desktop/crates/ui/src/redraw.rs";
export const PROVIDER_FOLDER_MESSAGE = providerFolders.message;
export const CLICK_HELPER_MESSAGE = "local test click helper can race layout. Use minicode_ui::settled::click or settled::bounds for a custom point";
const CLICK_HELPER = /\bfn\s+(\w+)[^{;]*\{/g;
const WINDOW_REFRESH = /(?:\bwindow\s*)?\.\s*refresh\s*\(\s*\)|\brefresh_windows\s*\(\s*\)/g;
export const SCROLL_BOUND_MESSAGE = "scroll container without a reasoned content bound; add an allowlist entry {file, scroll: <its .id(...) argument>, reason: \"bounded: <what caps the content>\" or \"virtualize: <follow-up>\"}, or draw its rows with minicode_ui::list::RowList or Feed";
export const SCROLL_UNNAMED_MESSAGE = "scroll container whose chain has no .id(...); set the id in the same builder chain so its allowlist entry names this container alone";
export const TIME_HOME = "desktop/crates/client/src/rules/time.rs";
const DATE_TEXT_HOME = "desktop/crates/platform/src/date/";
export const TIME_WORDING_MESSAGE = "time worded outside the shared time rule; word it with minicode_app_client::rules::time (format_relative, format_ago with an AgoStyle, format_date, format_day_time, format_day_label), as docs/features/time.md describes";
const IMAGE_MESSAGE = "image construction outside the restricted image decoder; use minicode_ui::photos::decoded_image, decoded_img or resource_img so SVG hrefs never read local files";

export const COMMENT_MESSAGE = "comment or doc attribute; say it with a name, a type, an assertion or a test";
const BASELINE = JSON.parse(readFileSync(join(dirname(fileURLToPath(import.meta.url)), "code-standards-baseline.json"), "utf8"));
export const ALLOWLIST = JSON.parse(readFileSync(join(dirname(fileURLToPath(import.meta.url)), "check-native-source-allowlist.json"), "utf8"));
for (const entry of ALLOWLIST) {
  if (!entry.file || !(entry.literal || entry.scroll) || !entry.reason?.trim()) throw new Error(`check-native-source-allowlist.json: every entry needs file, literal or scroll, and reason: ${JSON.stringify(entry)}`);
}

const BARE_LABEL = /\.aria_label\s*\(/g;
const RAW_TAB_STOP = /\.tab_stop\s*\(\s*true\s*\)|\.tab_index\s*\(/g;
const COLOR_CALL = /\b(?:rgb|rgba|hsl|hsla)\s*\(/g;
const HEX_STRING = /^#[0-9a-fA-F]{3,8}$/;
const FAMILY_CALL = /\b(?:font_family|font)\s*\(\s*$/;
const MONO_FAMILY_NAMES = new Set(["monospace", "SF Mono", "Menlo", "Monaco", "Consolas", "Liberation Mono", "Courier New"]);
export const TEST_MODULE = /#\[cfg\(test\)\]\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*\{/g;
export const TEST_SOURCE = /\/tests\/|\/tests\.rs$|_tests\.rs$/;

function files(path, excluded) {
  if (path === excluded || !existsSync(path)) return [];
  if (statSync(path).isFile()) return [path];
  return readdirSync(path, { withFileTypes: true }).flatMap((entry) => {
    if (entry.name === "target" || entry.name.startsWith(".")) return [];
    return files(join(path, entry.name), excluded);
  });
}

function lineAt(text, index) {
  let line = 1;
  for (let i = 0; i < index; i++) if (text[i] === "\n") line++;
  return line;
}

function rawStringEnd(text, start) {
  let i = start;
  let hashes = 0;
  while (text[i] === "#") {
    hashes++;
    i++;
  }
  if (text[i] !== '"') return -1;
  const close = `"${"#".repeat(hashes)}`;
  const end = text.indexOf(close, i + 1);
  return end < 0 ? text.length : end + close.length;
}

function quotedStringEnd(text, open) {
  let i = open + 1;
  while (i < text.length && text[i] !== '"') i += text[i] === "\\" ? 2 : 1;
  return Math.min(i + 1, text.length);
}

function charLiteralEnd(text, open) {
  if (text[open + 1] === "\\") {
    const end = text.indexOf("'", open + 2);
    return end < 0 ? -1 : end + 1;
  }
  const next = text.codePointAt(open + 1);
  if (next === undefined) return -1;
  const width = next > 0xffff ? 2 : 1;
  return text[open + 1 + width] === "'" ? open + 2 + width : -1;
}

const DOC_ATTRIBUTE = /^#!?\[\s*doc\s*=/;

function attributeEnd(text, start) {
  let depth = 0;
  let i = start + 1;
  while (i < text.length) {
    const c = text[i];
    const rawPrefix = c === "r" ? 1 : (c === "b" || c === "c") && text[i + 1] === "r" ? 2 : 0;
    const rawEnd = rawPrefix && !/[A-Za-z0-9_]/.test(text[i - 1]) ? rawStringEnd(text, i + rawPrefix) : -1;
    if (rawEnd > 0) i = rawEnd;
    else if (c === '"') i = quotedStringEnd(text, i);
    else {
      if (c === "[" || c === "(") depth++;
      else if ((c === "]" || c === ")") && --depth === 0) return i + 1;
      i++;
    }
  }
  return text.length;
}

export function commentEnd(text, index) {
  if (text[index] === "#") return attributeEnd(text, index);
  if (text[index + 1] === "/") {
    const end = text.indexOf("\n", index);
    return end < 0 ? text.length : end;
  }
  let depth = 1;
  let stop = index + 2;
  while (stop < text.length && depth) {
    if (text.slice(stop, stop + 2) === "/*") { depth++; stop += 2; }
    else if (text.slice(stop, stop + 2) === "*/") { depth--; stop += 2; }
    else stop++;
  }
  return stop;
}

export function commentSignature(text, index) {
  return createHash("sha256").update(text.slice(index, commentEnd(text, index))).digest("hex");
}

export function lexRust(text) {
  const comments = [];
  const strings = [];
  let code = "";
  let i = 0;
  const wordBefore = () => /[A-Za-z0-9_]/.test(text[i - 1] ?? "");
  while (i < text.length) {
    const c = text[i];
    const next = text[i + 1];
    if ((c === "/" && (next === "/" || next === "*")) || (c === "#" && DOC_ATTRIBUTE.test(text.slice(i, i + 32)))) {
      const stop = commentEnd(text, i);
      comments.push(i);
      code += text.slice(i, stop).replace(/[^\n]/g, " ");
      i = stop;
      continue;
    }
    const rawPrefix = c === "r" ? 1 : (c === "b" || c === "c") && next === "r" ? 2 : 0;
    if (rawPrefix && !wordBefore()) {
      const end = rawStringEnd(text, i + rawPrefix);
      if (end > 0) {
        const body = text.slice(i, end);
        strings.push({ index: i, value: body.slice(body.indexOf('"') + 1, body.lastIndexOf('"')) });
        code += body.replace(/[^\n]/g, " ");
        i = end;
        continue;
      }
    }
    const quote = c === '"' ? i : c === "b" && next === '"' && !wordBefore() ? i + 1 : -1;
    if (quote >= 0) {
      const end = quotedStringEnd(text, quote);
      strings.push({ index: i, value: text.slice(quote + 1, end - 1) });
      code += text.slice(i, end).replace(/[^\n]/g, " ");
      i = end;
      continue;
    }
    if (c === "'") {
      const end = charLiteralEnd(text, i);
      if (end > 0) {
        code += text.slice(i, end).replace(/[^\n]/g, " ");
        i = end;
        continue;
      }
    }
    code += c;
    i++;
  }
  return { code, comments, strings };
}

const RELATIVE_WORDS = /\bago\b|\bjust now\b/i;
const FORMAT_PLACEHOLDER = /\{[^{}]*\}/g;
const DATE_TEXT_CALL = /\b(?!self\b)\w+\s*\.\s*(?:date|weekday|clock|date_time)\s*\(\s*[^)\s]/g;

export function timeWording(path, code, strings, text) {
  if (path === TIME_HOME || path.startsWith(DATE_TEXT_HOME) || TEST_SOURCE.test(path)) return [];
  const tests = regions(code, TEST_MODULE);
  const words = strings.filter((string) => RELATIVE_WORDS.test(string.value.replace(FORMAT_PLACEHOLDER, ""))).map((string) => ({ index: string.index, literal: string.value }));
  const calls = [...code.matchAll(DATE_TEXT_CALL)].map((match) => {
    const open = match.index + match[0].lastIndexOf("(");
    return { index: match.index, literal: text.slice(match.index, closing(code, open) + 1).replace(/\s+/g, "") };
  });
  return [...words, ...calls]
    .filter((found) => !tests.some((region) => inside(found.index, region)))
    .map((found) => ({ ...found, message: TIME_WORDING_MESSAGE }));
}

const DRAW_FN = /\bfn\s+(?:render|request_layout|prepaint|paint)\s*[<(]/g;
const CANVAS = /\bcanvas\s*\(/g;
const CLOSURE = /(?<=(?:[(,=]|=>|\bmove)\s*)(?:move\s+)?\|[^|\n]*\|/g;
const FORMATTER_CALL = /\bSystemDateText\s*::\s*new\s*\(/g;
const NAMED_FN = /\bfn\s+\w+\s*(?:<[^{]*?>)?\s*\(/g;
const DRAWING_RETURN = /^\s*->\s*(?:(?:Option|Vec)\s*<\s*)?(?:gpui\s*::\s*)?(?:impl\s+(?:IntoElement|Element)\b|AnyElement\b|AnyView\b|Div\b|Stateful\s*<)/;
const DEFERRED_CALL = /\.(?:on_\w+|listener|spawn\w*|defer\w*|observe\w*|subscribe\w*)\s*\(/g;
const REDRAW_CALL = /\.(refresh|refresh_windows|notify|notify_paint)\s*\(/g;
const PAIRS = { "(": ")", "{": "}", "[": "]" };

export function closing(code, open) {
  const close = PAIRS[code[open]];
  let depth = 0;
  for (let i = open; i < code.length; i++) {
    if (code[i] === code[open]) depth++;
    else if (code[i] === close && --depth === 0) return i;
  }
  return code.length;
}

function expressionEnd(code, start) {
  let depth = 0;
  for (let i = start; i < code.length; i++) {
    const c = code[i];
    if (c in PAIRS) depth++;
    else if (c === ")" || c === "]" || c === "}") {
      if (depth === 0) return i;
      depth--;
    } else if ((c === "," || c === ";") && depth === 0) return i;
  }
  return code.length;
}

function closures(code) {
  return [...code.matchAll(CLOSURE)].map((match) => {
    let body = match.index + match[0].length;
    while (/\s/.test(code[body] ?? "")) body++;
    const end = code[body] === "{" ? closing(code, body) : expressionEnd(code, body);
    return [match.index, end];
  });
}

const inside = (index, [start, end]) => index > start && index < end;

export function redrawsWhileDrawing(code) {
  const lambdas = closures(code);
  const bodies = [...code.matchAll(DRAW_FN)].map((match) => {
    const params = closing(code, code.indexOf("(", match.index));
    const open = code.indexOf("{", params);
    return open < 0 ? [params, params] : [open, closing(code, open)];
  });
  const canvases = [...code.matchAll(CANVAS)].map((match) => {
    const open = match.index + match[0].length - 1;
    return [open, closing(code, open)];
  });
  const drawn = (index) => {
    const enclosing = lambdas.filter((lambda) => inside(index, lambda));
    const innermost = enclosing.sort((a, b) => b[0] - a[0])[0];
    if (!innermost) return bodies.some((body) => inside(index, body));
    return canvases.some((canvas) => inside(innermost[0], canvas)
      && !lambdas.some((outer) => outer !== innermost && inside(innermost[0], outer) && inside(outer[0], canvas)));
  };
  return [...code.matchAll(REDRAW_CALL)]
    .filter((match) => drawn(match.index))
    .map((match) => ({
      index: match.index,
      message: `${match[1]}() while drawing, which GPUI drops; call minicode_ui::redraw::redraw_next_frame`,
    }));
}

export function formattersWhileDrawing(path, code) {
  if (TEST_SOURCE.test(path)) return [];
  const tests = [...code.matchAll(TEST_MODULE)].map((match) => {
    const open = match.index + match[0].length - 1;
    return [open, closing(code, open)];
  });
  const drawing = [...code.matchAll(NAMED_FN)].flatMap((match) => {
    const params = closing(code, match.index + match[0].length - 1);
    const open = code.indexOf("{", params);
    if (open < 0 || code.slice(params + 1, open).includes(";")) return [];
    const draws = new RegExp(DRAW_FN.source).test(match[0]) || DRAWING_RETURN.test(code.slice(params + 1, open));
    return draws ? [[open, closing(code, open)]] : [];
  });
  const deferred = [...code.matchAll(DEFERRED_CALL)].map((match) => {
    const open = match.index + match[0].length - 1;
    return [open, closing(code, open)];
  });
  return [...code.matchAll(FORMATTER_CALL)]
    .filter((match) => drawing.some((body) => inside(match.index, body)))
    .filter((match) => !deferred.some((call) => inside(match.index, call)))
    .filter((match) => !tests.some((region) => inside(match.index, region)))
    .map((match) => ({ index: match.index, message: FORMATTER_IN_DRAW_MESSAGE }));
}

const CLICK = /\.on_click\s*\(/g;
const BUILDER_CALL = /\.(?:when|when_some|when_none|when_else|map)\s*$/;
const SELF_CLOSURE = /^\s*(?:move\s+)?\|\s*(\w+)\s*(?::[^|]*)?\|\s*(\w+)\b/;
const POINTER = /\.(?:cursor(?:_\w+)?|reachable|button_stop|track_button)\s*\(/;
const STOP_ONLY = /^\.on_click\s*\(\s*(?:move\s+)?\|[^|]*\|\s*\{?\s*cx\s*\.\s*stop_propagation\s*\(\s*\)\s*;?\s*\}?\s*\)/;
const DIV_ROOT = /^\s*(?:move\s+)?(?:\|[^|]*\|\s*)?(?:gpui\s*::\s*)?div\s*\(\s*\)/;

function chainStart(code, from) {
  let depth = 0;
  let argument;
  for (let i = from - 1; i >= 0; i--) {
    const c = code[i];
    if (c === ")" || c === "]" || c === "}") depth++;
    else if (c in PAIRS) {
      if (depth === 0) return { start: argument ?? i + 1, open: i };
      depth--;
    } else if (depth === 0 && c === "," && argument === undefined) argument = i + 1;
    else if (depth === 0 && (c === ";" || (c === "=" && !"=>".includes(code[i + 1]) && !"=!<>".includes(code[i - 1])))) {
      return { start: argument ?? i + 1, open: -1 };
    }
  }
  return { start: argument ?? 0, open: -1 };
}

function chainEnd(code, from) {
  let end = from;
  for (;;) {
    let i = end;
    while (/\s/.test(code[i] ?? "")) i++;
    if (code[i] === "?") {
      end = i + 1;
      continue;
    }
    const call = code[i] === "." && /^\.\s*[A-Za-z_]\w*(?:::<[^>]*>)?\s*/.exec(code.slice(i));
    if (!call) return end;
    i += call[0].length;
    end = code[i] === "(" ? closing(code, i) + 1 : i;
  }
}

const SCROLL_HANDLER = /(?:\.on_scroll_wheel|\bafter_scroll|\bset_scroll_handler)\s*\(/g;
const REFRESH = /\.\s*refresh\s*\(|\brefresh_windows\s*\(/g;

export function refreshesInScrollHandlers(code) {
  const handlers = [...code.matchAll(SCROLL_HANDLER)].map((match) => {
    const open = match.index + match[0].length - 1;
    return [open, closing(code, open)];
  });
  return [...code.matchAll(REFRESH)]
    .filter((match) => handlers.some((handler) => inside(match.index, handler)))
    .map((match) => ({ index: match.index, message: SCROLL_REFRESH_MESSAGE }));
}

const SCROLL_CALL = /\.\s*overflow(?:_y)?_scroll\s*\(\s*\)/g;

function topLevelId(code, text, start, end) {
  let depth = 0;
  for (let i = start; i < end; i++) {
    const c = code[i];
    if (c in PAIRS) depth++;
    else if (c === ")" || c === "]" || c === "}") depth--;
    else if (depth === 0 && c === ".") {
      const call = /^\.\s*id\s*\(/.exec(code.slice(i, i + 16));
      if (!call) continue;
      const open = i + call[0].length - 1;
      const argument = text.slice(open + 1, closing(code, open)).trim();
      const quoted = /^"([^"\\]*)"$/.exec(argument);
      return quoted ? quoted[1] : argument.replace(/\s+/g, "");
    }
  }
  return undefined;
}

export function scrollContainers(code, text) {
  return [...code.matchAll(SCROLL_CALL)].map((match) => {
    let { start, open } = chainStart(code, match.index);
    let id = topLevelId(code, text, start, chainEnd(code, match.index));
    while (id === undefined && open >= 0) {
      if (code[open] === "{" && /\|[^|]*\|\s*$/.test(code.slice(0, open))) {
        ({ start, open } = chainStart(code, open));
        continue;
      }
      if (!BUILDER_CALL.test(code.slice(0, open))) break;
      const call = closing(code, open);
      ({ start, open } = chainStart(code, open));
      id = topLevelId(code, text, start, chainEnd(code, call + 1));
    }
    return { index: match.index, id };
  });
}

export function clicksWithoutPointer(code) {
  return [...code.matchAll(CLICK)].filter((match) => {
    if (STOP_ONLY.test(code.slice(match.index))) return false;
    let { start, open } = chainStart(code, match.index);
    let chain = code.slice(start, chainEnd(code, match.index));
    for (;;) {
      const closure = SELF_CLOSURE.exec(chain);
      if (open < 0 || !BUILDER_CALL.test(code.slice(0, open)) || !closure || closure[1] !== closure[2]) break;
      const call = closing(code, open);
      ({ start, open } = chainStart(code, open));
      chain = code.slice(start, chainEnd(code, call + 1));
    }
    return DIV_ROOT.test(chain) && !POINTER.test(chain);
  }).map((match) => ({ index: match.index, message: CLICK_CURSOR_MESSAGE }));
}

const FIELD_ENTITY = /\b(\w+)\s*:\s*(?:gpui\s*::\s*)?Entity\s*<\s*(?:minicode_ui\s*::\s*)?(?:field\s*::\s*)?Field\s*>/g;
const FIELD_LET = /\blet\s+(\w+)\s*=\s*cx\s*\.\s*new\s*\(/g;
const FRAME_CALL = /\.(?:border_1|border_2|rounded(?:_\w+)?|bg)\s*\(/;

function regions(code, pattern) {
  return [...code.matchAll(pattern)].map((match) => {
    const open = match.index + match[0].length - 1;
    return [open, closing(code, open)];
  });
}

export function fieldMembers(code) {
  return [...code.matchAll(/\bstruct\s+(\w+)[^{;()]*\{/g)].map((match) => {
    const open = match.index + match[0].length - 1;
    const body = code.slice(open + 1, closing(code, open));
    return [match[1], [...body.matchAll(FIELD_ENTITY)].map((member) => member[1])];
  });
}

export function framedFields(path, code, crateMembers = new Map()) {
  if (path.startsWith(INPUT_HOME) || TEST_SOURCE.test(path)) return [];
  const structs = regions(code, /\bstruct\s+\w+[^{;()]*\{/g);
  const implemented = new Set([...code.matchAll(/\bimpl(?:\s*<[^>]*>)?\s+(?:[\w:]+(?:<[^>]*>)?\s+for\s+)?(\w+)/g)].map((match) => match[1]));
  const members = new Set([...implemented].flatMap((name) => crateMembers.get(name) ?? []));
  for (const match of code.matchAll(FIELD_ENTITY)) {
    if (structs.some((region) => inside(match.index, region))) members.add(match[1]);
  }
  const bodies = regions(code, /\bfn\s+\w+[^{;]*\{/g);
  const scope = (index) => bodies.filter((body) => inside(index, body)).sort((a, b) => b[0] - a[0])[0];
  const locals = [];
  for (const match of code.matchAll(FIELD_ENTITY)) {
    if (!structs.some((region) => inside(match.index, region))) locals.push({ name: match[1], body: scope(match.index) });
  }
  for (const match of code.matchAll(FIELD_LET)) {
    const open = match.index + match[0].length - 1;
    if (/\bField\s*::\s*new\s*\(/.test(code.slice(open, closing(code, open)))) locals.push({ name: match[1], body: scope(match.index) });
  }
  if (!members.size && !locals.length) return [];
  const tests = regions(code, TEST_MODULE);
  return [...code.matchAll(/\.child\s*\(/g)].filter((match) => {
    if (tests.some((region) => inside(match.index, region))) return false;
    const open = match.index + match[0].length - 1;
    const argument = code.slice(open + 1, closing(code, open)).trim();
    const named = /^((?:self|page|this)\s*\.\s*)?(\w+)(?:\s*\.\s*clone\s*\(\s*\))?$/.exec(argument);
    if (!named) return false;
    const field = named[1]
      ? members.has(named[2])
      : locals.some((local) => local.name === named[2] && local.body && inside(match.index, local.body));
    if (!field) return false;
    const framed = (from) => {
      const { start, open: parent } = chainStart(code, from);
      if (!DIV_ROOT.test(code.slice(start))) return { hit: false, parent: -1 };
      return { hit: FRAME_CALL.test(code.slice(start, chainEnd(code, from))), parent };
    };
    const own = framed(match.index);
    return own.hit || (own.parent > 0 && /\.child\s*$/.test(code.slice(0, own.parent)) && framed(own.parent).hit);
  }).map((match) => ({ index: match.index, message: FRAMED_FIELD_MESSAGE }));
}

export const GLYPH_RADIUS_LIMIT = 4;

export function floatConstants(code) {
  return [...code.matchAll(/\bconst\s+(\w+)\s*:\s*f32\s*=\s*([0-9.]+)\s*;/g)].map((match) => [match[1], Number(match[2])]);
}

export function radiusLiterals(path, code, crateConstants = new Map()) {
  if (path.startsWith(RADIUS_HOME) || TEST_SOURCE.test(path) || /\/examples\//.test(path)) return [];
  const constants = new Map([...crateConstants, ...floatConstants(code)]);
  return [...code.matchAll(/\.rounded(?:_\w+)?\s*\(\s*(?:gpui\s*::\s*)?px\s*\(\s*([^)]*?)\s*\)/g)]
    .filter((match) => {
      const value = /^[0-9.]+$/.test(match[1]) ? Number(match[1]) : constants.get(match[1]);
      return value === undefined || value >= GLYPH_RADIUS_LIMIT;
    })
    .map((match) => ({ index: match.index, message: RADIUS_LITERAL_MESSAGE }));
}

export function familyLiterals(path, code, strings) {
  if (path === FONT_HOME || TEST_SOURCE.test(path)) return [];
  const tests = [...code.matchAll(TEST_MODULE)].map((match) => {
    const open = match.index + match[0].length - 1;
    return [open, closing(code, open)];
  });
  return strings
    .filter((string) => MONO_FAMILY_NAMES.has(string.value) || FAMILY_CALL.test(code.slice(Math.max(0, string.index - 40), string.index)))
    .filter((string) => !tests.some((region) => inside(string.index, region)))
    .map((string) => ({ index: string.index, message: FAMILY_LITERAL_MESSAGE }));
}

export function fontSizes(path, code) {
  if (path === TYPE_SCALE_HOME || TEST_SOURCE.test(path) || !TYPE_SCALE_ROOTS.some((root) => path.startsWith(root))) return [];
  const tests = [...code.matchAll(TEST_MODULE)].map((match) => {
    const open = match.index + match[0].length - 1;
    return [open, closing(code, open)];
  });
  const outsideTests = (match) => !tests.some((region) => inside(match.index, region));
  const sized = [...code.matchAll(/\.text_size\s*\(/g)].filter((match) => {
    const open = match.index + match[0].length - 1;
    const argument = code.slice(open + 1, closing(code, open)).trim();
    return /^(?:gpui::)?px\s*\(\s*(?:[0-9]|[A-Z]|if\b)|^[0-9]|^[A-Z][A-Z0-9_]*$/.test(argument);
  });
  const rem = [...code.matchAll(/\.text_(?:xs|sm|base|lg|xl|2xl|3xl)\s*\(\s*\)/g)];
  return [
    ...sized.filter(outsideTests).map((match) => ({ index: match.index, message: FONT_SIZE_MESSAGE })),
    ...rem.filter(outsideTests).map((match) => ({ index: match.index, message: REM_STEP_MESSAGE })),
  ];
}

export function scanText(path, text, allowlist = ALLOWLIST, crateMembers = new Map(), crateConstants = new Map(), frozenComments = BASELINE.files[path]?.comments ?? [], consumed = new Set()) {
  const { code, comments, strings } = lexRust(text);
  const occurrences = new Map();
  function exempt(literal, counted = true) {
    const occurrence = (occurrences.get(literal) ?? 0) + 1;
    occurrences.set(literal, occurrence);
    const entry = allowlist.find(item => item.file === path && item.literal === literal && item.reason?.trim() && (counted ? item.occurrence === occurrence : occurrence === 1));
    if (entry) consumed.add(entry);
    return Boolean(entry);
  }
  const used = new Map();
  const findings = comments.filter((index) => {
    const signature = commentSignature(text, index);
    const occurrence = (used.get(signature) ?? 0) + 1;
    used.set(signature, occurrence);
    return occurrence > frozenComments.filter((entry) => entry.signature === signature).length;
  }).map((index) => ({ index, message: COMMENT_MESSAGE }));
  findings.push(...redrawsWhileDrawing(code));
  findings.push(...formattersWhileDrawing(path, code));
  findings.push(...refreshesInScrollHandlers(code));
  findings.push(...familyLiterals(path, code, strings));
  findings.push(...fontSizes(path, code));
  findings.push(...timeWording(path, code, strings, text).filter((finding) => !allowlist.some((entry) => entry.file === path && entry.literal === finding.literal)));
  if (!path.startsWith("desktop/crates/ui/src/") && !TEST_SOURCE.test(path)) {
    const tests = regions(code, TEST_MODULE);
    const custom = allowlist.some((entry) => entry.file === path && entry.literal === "Popover::new(" && typeof entry.reason === "string" && entry.reason.trim().length > 0);
    if (!custom) {
      for (const match of code.matchAll(/\bPopover\s*::\s*new\s*\(/g)) {
        if (!tests.some((region) => inside(match.index, region))) findings.push({ index: match.index, message: "popover outside the shared picker kit; use minicode_ui::menu::picker or add a reasoned custom-content allowlist entry" });
      }
    }
  }
  findings.push(...framedFields(path, code, crateMembers).filter((finding) => {
    const open = code.indexOf("(", finding.index);
    const literal = text.slice(finding.index, closing(code, open) + 1).replace(/\s+/g, "");
    return !allowlist.some((entry) => entry.file === path && entry.literal === literal);
  }));
  findings.push(...radiusLiterals(path, code, crateConstants).filter((finding) => {
    const open = code.indexOf("(", finding.index);
    const literal = text.slice(finding.index, closing(code, open) + 1).replace(/\s+/g, "");
    return !allowlist.some((entry) => entry.file === path && entry.literal === literal);
  }));
  if (!TEST_SOURCE.test(path)) {
    const tests = [...code.matchAll(TEST_MODULE)].map((match) => {
      const open = match.index + match[0].length - 1;
      return [open, closing(code, open)];
    });
    findings.push(...clicksWithoutPointer(code).filter((finding) => !tests.some((region) => inside(finding.index, region))));
  }
  if (path !== REDRAW_HOME && !TEST_SOURCE.test(path)) {
    const tests = regions(code, TEST_MODULE);
    const reported = new Set(findings.map((finding) => finding.index));
    for (const match of code.matchAll(WINDOW_REFRESH)) {
      if (tests.some((region) => inside(match.index, region))) continue;
      const literal = text.slice(match.index, match.index + match[0].length).replace(/\s+/g, "");
      if (reported.has(match.index) || reported.has(code.indexOf(".", match.index))) continue;
      if (!exempt(literal)) {
        findings.push({ index: match.index, message: WINDOW_REFRESH_MESSAGE });
      }
    }
  }
  if (!TEST_SOURCE.test(path)) {
    const tests = regions(code, TEST_MODULE);
    for (const string of strings) {
      if (!providerFolders.path.test(string.value) || tests.some((region) => inside(string.index, region))) continue;
      if (!exempt(string.value, false)) findings.push({ index: string.index, message: PROVIDER_FOLDER_MESSAGE });
    }
  }
  if (path !== "desktop/crates/ui/src/settled.rs" && (TEST_SOURCE.test(path) || /\b(?:VisualTestContext|TestAppContext|Flow)\b/.test(code))) {
    for (const match of code.matchAll(CLICK_HELPER)) {
      if (/#\[(?:gpui::)?test(?:\([^)]*\))?\]\s*(?:async\s+)?$/.test(code.slice(0, match.index))) continue;
      const open = match.index + match[0].length - 1;
      const body = code.slice(open + 1, closing(code, open));
      if (!/\.\s*simulate_click\s*\(/.test(body) || !/\.\s*(?:debug_bounds|center|bounds)\b/.test(body)) continue;
      if (/\bsettled\s*::\s*bounds\s*\(/.test(body) && !/\.\s*debug_bounds\b/.test(body)) continue;
      if (!exempt("fn " + match[1])) {
        findings.push({ index: match.index, message: CLICK_HELPER_MESSAGE });
      }
    }
  }
  const sleeps = new Map();
  for (const match of code.matchAll(/\b(?:std\s*::\s*)?thread\s*::\s*sleep\s*\(/g)) {
    const open = match.index + match[0].length - 1;
    const literal = text.slice(match.index, closing(code, open) + 1);
    const occurrence = (sleeps.get(literal) ?? 0) + 1;
    sleeps.set(literal, occurrence);
    if (!allowlist.some((entry) => entry.file === path && entry.literal === literal && entry.occurrence === occurrence)) {
      findings.push({ index: match.index, message: "thread sleep blocks executor time; use advance_clock or a positive completion signal; real-I/O baseline waits need a counted, reasoned allowlist entry" });
    }
  }
  if (path !== IMAGE_HOME && !TEST_SOURCE.test(path)) {
    const tests = [...code.matchAll(TEST_MODULE)].map((match) => {
      const open = match.index + match[0].length - 1;
      return [open, closing(code, open)];
    });
    const rawImages = /\b(?:Image\s*::\s*from_bytes\s*\(|Image\s*\{|ImageSource\s*::\s*(?:from|Resource|Image)\s*\(|img\s*\(|(?:parse_svg|render_single_frame|to_image_data)\s*\()/g;
    for (const match of code.matchAll(rawImages)) {
      if (tests.some((region) => inside(match.index, region))) continue;
      const open = match.index + match[0].length - 1;
      const fields = code.slice(open + 1, closing(code, open));
      if (code[open] === "{" && !["format", "bytes"].every((field) => new RegExp(`\\b${field}\\s*(?:[:,}]|$)`).test(fields))) continue;
      const literal = text.slice(match.index, closing(code, open) + 1);
      if (!allowlist.some((entry) => entry.file === path && entry.literal === literal)) {
        findings.push({ index: match.index, message: IMAGE_MESSAGE });
      }
    }
  }
  if (!path.startsWith(SCROLL_HOME) && !TEST_SOURCE.test(path)) {
    const tests = [...code.matchAll(TEST_MODULE)].map((match) => {
      const open = match.index + match[0].length - 1;
      return [open, closing(code, open)];
    });
    for (const { index, id } of scrollContainers(code, text)) {
      if (tests.some((region) => inside(index, region))) continue;
      if (id === undefined) findings.push({ index, message: SCROLL_UNNAMED_MESSAGE });
      else if (!allowlist.some((entry) => entry.file === path && entry.scroll === id)) findings.push({ index, message: SCROLL_BOUND_MESSAGE });
    }
  }
  if (path !== LIST_SCROLL_HOME) {
    for (const match of code.matchAll(/\bset_scroll_handler\s*\(/g)) findings.push({ index: match.index, message: LIST_SCROLL_MESSAGE });
  }
  if (path !== NAMED_HOME) {
    for (const match of code.matchAll(BARE_LABEL)) findings.push({ index: match.index, message: BARE_LABEL_MESSAGE });
  }
  if (!TAB_STOP_HOMES.includes(path)) {
    for (const match of code.matchAll(RAW_TAB_STOP)) findings.push({ index: match.index, message: RAW_TAB_STOP_MESSAGE });
  }
  if (!path.startsWith(THEME_CRATE)) {
    const allowed = (literal) => allowlist.some((entry) => entry.file === path && entry.literal === literal);
    for (const match of code.matchAll(COLOR_CALL)) {
      const literal = match[0].replace(/\s+/g, "");
      if (!allowed(literal)) findings.push({ index: match.index, message: `colour literal ${literal}` });
    }
    for (const string of strings) {
      if (HEX_STRING.test(string.value) && !allowed(string.value)) findings.push({ index: string.index, message: `colour literal "${string.value}"` });
    }
  }
  return findings.sort((a, b) => a.index - b.index).map(({ index, message }) => `${path}:${lineAt(text, index)}: ${message}`);
}

export function staleScrollEntries(texts, allowlist = ALLOWLIST) {
  return allowlist.filter((entry) => {
    if (!entry.scroll) return false;
    const text = texts.get(entry.file);
    return text === undefined || !scrollContainers(lexRust(text).code, text).some(({ id }) => id === entry.scroll);
  });
}

export function checkNativeSource(root = repository, allowlist = ALLOWLIST) {
  const scanned = SCANNED_ROOTS.flatMap((path) => files(resolve(root, path)))
    .map((file) => relative(root, file).split(sep).join("/"))
    .filter((file) => file.endsWith(".rs"));
  const texts = new Map(scanned.map((file) => [file, readFileSync(join(root, file), "utf8")]));
  const crateOf = (file) => file.split("/").slice(0, 3).join("/");
  const members = new Map();
  const constants = new Map();
  for (const [file, text] of texts) {
    const crate = crateOf(file);
    if (!members.has(crate)) members.set(crate, new Map());
    if (!constants.has(crate)) constants.set(crate, new Map());
    for (const [name, value] of floatConstants(lexRust(text).code)) constants.get(crate).set(name, value);
    for (const [name, fields] of fieldMembers(lexRust(text).code)) {
      members.get(crate).set(name, [...(members.get(crate).get(name) ?? []), ...fields]);
    }
  }
  const consumed = new Set();
  const findings = scanned.flatMap((file) => scanText(file, texts.get(file), allowlist, members.get(crateOf(file)), constants.get(crateOf(file)), undefined, consumed));
  for (const entry of allowlist) {
    if (!entry.literal || consumed.has(entry)) continue;
    if (/^(?:window\.refresh\(\)|refresh_windows\(\)|fn \w+)$/.test(entry.literal) || providerFolders.path.test(entry.literal)) {
      findings.push("scripts/check-native-source-allowlist.json: stale " + entry.literal + " for " + entry.file);
    }
  }
  for (const entry of staleScrollEntries(texts, allowlist)) {
    findings.push(`scripts/check-native-source-allowlist.json: scroll entry ${JSON.stringify(entry.scroll)} for ${entry.file} matches no scroll container in that file; delete the entry`);
  }
  for (const path of SCANNED_ROOTS) {
    if (!existsSync(resolve(root, path))) findings.push(`native-source: missing root ${path}`);
    else if (!scanned.some(file => file.startsWith(`${path}/`))) findings.push(`native-source: no Rust source in ${path}`);
  }
  const native = resolve(root, "desktop");
  const sources = files(native, join(native, "vendor"))
    .filter((file) => file.endsWith(".rs"))
    .map((file) => relative(root, file).split(sep).join("/"));
  const counts = new Map(sources.map((file) => {
    const text = readFileSync(join(root, file), "utf8");
    return [file, text.length ? text.split("\n").length - Number(text.endsWith("\n")) : 0];
  }));
  for (const [file, lines] of counts) {
    if (lines > LINE_LIMIT) {
      findings.push(`${file}:${LINE_LIMIT + 1}: ${lines} lines exceeds the ${LINE_LIMIT}-line limit; split this file`);
    }
  }
  return { files: sources.length, findings };
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const { files: count, findings } = checkNativeSource();
  if (findings.length) {
    console.error(findings.join("\n"));
    console.error(`native-source: ${findings.length} findings; native Rust has no comments, colours come from desktop/crates/theme, nothing asks for a redraw while drawing, refreshes from a scroll handler or refreshes whole windows outside minicode_ui::redraw, every app scroll container names its content bound, every label comes with its role, font families come from minicode_ui::font, font sizes come from minicode_ui::type_scale, clickable elements show the pointing hand, button-like tab stops leave focus alone on a mouse press, list scroll callbacks run after dispatch, times are worded by the shared time rule, provider CLI folders are read by the daemon, and files stay within ${LINE_LIMIT} lines`);
    process.exit(1);
  }
  console.log(`native-source: ok (${count} files)`);
}
