import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs';
import { basename, dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const repository = resolve(dirname(fileURLToPath(import.meta.url)), '..');

export const CHECKED_DOCS = ['AGENTS.md', 'backend/AGENTS.md', 'mobile/minibot-mobile/AGENTS.md', 'DEV.md', 'backend/DEV.md', 'test/TESTING.md', 'desktop/vendor/PATCHES.md', 'mobile/minibot-mobile/README.md'];
export const CHECKED_DOC_FOLDERS = ['docs/features', 'backend/docs'];
export const SYMBOL_WINDOW = 3;

const LINK = /!?\[((?:[^[\]]|\[[^\]]*\])*)\]\(([^()\s]+)(?:\s+"[^"]*")?\)/g;
const LINE_ANCHOR = /^L(\d+)(?:-L?(\d+))?$/;
const SYMBOL = /^[A-Za-z_$][\w$]*(?:(?:::|\.|#)[A-Za-z_$][\w$]*)*(?:\(\))?$/;
const FENCE = /^\s*(```|~~~)/;

export function docsToCheck(root) {
  const folders = CHECKED_DOC_FOLDERS.flatMap(folder => {
    const absolute = join(root, folder);
    if (!existsSync(absolute)) return [];
    return readdirSync(absolute).filter(name => name.endsWith('.md')).sort().map(name => `${folder}/${name}`);
  });
  return [...CHECKED_DOCS.filter(doc => existsSync(join(root, doc))), ...folders];
}

function codeSpans(line) {
  const spans = [];
  const runs = [...line.matchAll(/`+/g)];
  for (let open = 0; open < runs.length; open += 1) {
    const close = runs.findIndex((run, index) => index > open && run[0].length === runs[open][0].length);
    if (close === -1) continue;
    spans.push([runs[open].index, runs[close].index + runs[close][0].length]);
    open = close;
  }
  return spans;
}

export function linksIn(markdown) {
  const links = [];
  let fenced = false;
  markdown.split('\n').forEach((line, index) => {
    if (FENCE.test(line)) {
      fenced = !fenced;
      return;
    }
    if (fenced) return;
    const spans = codeSpans(line);
    for (const match of line.matchAll(LINK)) {
      if (spans.some(([start, end]) => match.index > start && match.index < end)) continue;
      links.push({ line: index + 1, text: match[1], target: match[2] });
    }
  });
  return links;
}

function lineCount(text) {
  const lines = text.split('\n');
  return text.endsWith('\n') ? lines.length - 1 : lines.length;
}

function symbolOf(text, file) {
  const bare = text.replaceAll('`', '').trim();
  if (!SYMBOL.test(bare) || bare === basename(file)) return undefined;
  return bare.replace(/\(\)$/, '').split(/::|\.|#/).at(-1);
}

function mentions(line, symbol) {
  const escaped = symbol.replaceAll('$', '\\$');
  return new RegExp(`(^|[^\\w$])${escaped}($|[^\\w$])`).test(line);
}

export function checkLink(root, doc, link) {
  if (/^[a-z][a-z0-9+.-]*:/i.test(link.target) || link.target.startsWith('#')) return undefined;
  const [pathPart, anchor = ''] = link.target.split('#');
  const path = decodeURIComponent(pathPart.split('?')[0]);
  const where = `${doc}:${link.line}: [${link.text}](${link.target})`;
  const absolute = path.startsWith('/') ? join(root, path) : resolve(root, dirname(doc), path);
  const shown = relative(root, absolute);
  if (!existsSync(absolute)) return `${where}: ${shown} does not exist; point the link at the file that holds it now`;
  const range = LINE_ANCHOR.exec(anchor);
  if (!range) return undefined;
  if (statSync(absolute).isDirectory()) return `${where}: ${shown} is a folder, so a line anchor cannot point into it`;
  const text = readFileSync(absolute, 'utf8');
  const lines = text.split('\n');
  const total = lineCount(text);
  const first = Number(range[1]);
  const last = Number(range[2] ?? range[1]);
  if (first < 1 || last < first || last > total) return `${where}: lines ${first}-${last} are not inside ${shown}, which has ${total} lines; find the symbol and link its current line`;
  const symbol = symbolOf(link.text, absolute);
  if (!symbol) return undefined;
  const from = Math.max(1, first - SYMBOL_WINDOW);
  const to = Math.min(total, last + SYMBOL_WINDOW);
  if (lines.slice(from - 1, to).some(line => mentions(line, symbol))) return undefined;
  const found = lines.flatMap((line, index) => (mentions(line, symbol) ? [index + 1] : [])).slice(0, 5);
  const hint = found.length ? `it appears at line ${found.join(', ')}` : 'it does not appear in the file';
  return `${where}: ${symbol} is not on lines ${from}-${to} of ${shown}; ${hint}`;
}

export function checkDocLinks(root) {
  const problems = [];
  let checked = 0;
  const docs = docsToCheck(root);
  for (const doc of docs) {
    for (const link of linksIn(readFileSync(join(root, doc), 'utf8'))) {
      checked += 1;
      const problem = checkLink(root, doc, link);
      if (problem) problems.push(problem);
    }
  }
  return { problems, checked, docs: docs.length };
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const root = resolve(process.argv[2] ?? repository);
  const { problems, checked, docs } = checkDocLinks(root);
  if (problems.length) {
    for (const problem of problems) console.error(problem);
    console.error(`doc links: ${problems.length} of ${checked} links in ${docs} docs do not resolve`);
    process.exitCode = 1;
  } else {
    console.log(`doc links: all ${checked} links in ${docs} docs resolve`);
  }
}
