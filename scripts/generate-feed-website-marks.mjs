import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { readFileSync, writeFileSync } from 'node:fs';

const ui = new URL('../desktop/crates/ui/', import.meta.url);
const source = readFileSync(new URL('src/website_icons.rs', ui), 'utf8');
const entries = [...source.matchAll(/&\[(.+)\],\s*"minicode\/websites\/(.+)\.svg",\s*include_bytes!\("\.\.\/(.+)"\)/g)];
if (!entries.length || entries.length !== source.split('include_bytes!').length - 1) {
  throw new Error('Could not read all desktop website marks');
}
const folder = new URL('../packages/ui-native/src/markdown/', import.meta.url);
const output = new URL('websiteMarks.json', folder);
const cell = 14;
const columns = Math.ceil(Math.sqrt(entries.length));
const side = columns * cell;
const marks = entries.map(([, aliases, name]) => [JSON.parse(`[${aliases}]`), name]);
const svg = entries.map(([, , name, path], index) => {
  const source = readFileSync(new URL(path, ui), 'utf8').trim();
  const root = /^<svg\b([^>]*)>/.exec(source);
  if (!root || !/\bviewBox=/.test(root[1])) throw new Error(`Missing SVG viewBox for ${name}`);
  const attributes = root[1].replace(/\s(?:width|height)="[^"]*"/g, '');
  const x = (index % columns) * cell;
  const y = Math.floor(index / columns) * cell;
  return `<svg x="${x}" y="${y}" width="${cell}" height="${cell}"${attributes}>${source.slice(root[0].length)}`;
}).join('');
const atlas = `<svg xmlns="http://www.w3.org/2000/svg" width="${side}" height="${side}" viewBox="0 0 ${side} ${side}" color="black">${svg}</svg>`;
const markWidth = cell + 6;
const chat = new URL('../mobile/minicode-mobile/src/chat/', import.meta.url);
const fileSource = readFileSync(new URL('fileIcons.ts', chat), 'utf8');
const files = [...fileSource.matchAll(/^  "\w+": ("<svg .+<\/svg>"),$/gm)];
if (!files.length || files.length !== fileSource.split('<svg ').length - 1) throw new Error('Could not read all file icons');
const fileTiles = files.map(([, raw], index) => JSON.parse(raw).replace('<svg ', `<svg x="${index * markWidth}" y="0" width="${cell}" height="${cell}" `));
const fileStrip = `<svg xmlns="http://www.w3.org/2000/svg" width="${markWidth * files.length}" height="${cell}">${fileTiles.join('')}</svg>`;
function linkIcon(path) {
  const icon = readFileSync(new URL(`assets/icons/${path}.svg`, ui), 'utf8').trim()
    .replace('<svg', '<svg x="0" y="0"')
    .replace(/width="24" height="24"/, `width="${cell}" height="${cell}"`);
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${markWidth}" height="${cell}">${icon}</svg>`;
}
const hash = data => createHash('sha256').update(data).digest('hex');
const check = process.argv.includes('--check');
const sources = [['website-marks', atlas], ['website-globe', linkIcon('hugeicons/globe')], ['folder-symlink', linkIcon('lucide/folder-symlink')], ['file-marks', fileStrip, chat]];
const images = sources.flatMap(([label, source, destination = folder]) => [1, 2, 3].map(scale => {
  const name = `${label}${scale === 1 ? '' : `@${scale}x`}.png`;
  const path = new URL(name, destination);
  const bytes = check
    ? readFileSync(path)
    : execFileSync('rsvg-convert', ['--zoom', String(scale)], { input: source });
  return { name, path, bytes };
}));
const sourceHash = hash(sources.map(([, source]) => source).join(''));
const json = `{\n  "cell": ${cell},\n  "columns": ${columns},\n  "markWidth": ${markWidth},\n  "source": "${sourceHash}",\n  "images": ${JSON.stringify(Object.fromEntries(images.map(({ name, bytes }) => [name, hash(bytes)])))},\n  "marks": [\n    ${marks.map(mark => JSON.stringify(mark)).join(',\n    ')}\n  ]\n}\n`;
if (check) {
  if (readFileSync(output, 'utf8') !== json) throw new Error('Run node scripts/generate-feed-website-marks.mjs');
} else {
  for (const { path, bytes } of images) writeFileSync(path, bytes);
  writeFileSync(output, json);
}
