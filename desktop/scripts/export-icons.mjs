import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, renameSync, rmSync, statSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const repository = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const ui = join(repository, "desktop/crates/ui");

const OUTPUTS = ["assets/icons", "assets/hugeicons.LICENSE", "assets/lucide.LICENSE", "assets/material-icons.json", "assets/material-icons.LICENSE", "src/icon/names.rs", "src/icon/names"];

export const HUGEICONS_STROKE = "1.75";
export const LUCIDE_STROKE = "2";
const HUGEICONS_PROPS = { stroke: "currentColor", strokeWidth: HUGEICONS_STROKE };

export function filledHugeicon(nodes, defaults = {}) {
  return svg(nodes, HUGEICONS_STROKE, defaults, { ...HUGEICONS_PROPS, fill: "currentColor" });
}

export function markHugeicon(nodes) {
  return svg(nodes, HUGEICONS_STROKE, {}, { fill: "currentColor", stroke: "none" });
}

const kebab = (name) => name.replace(/([a-z0-9])([A-Z])/g, "$1-$2").replace(/([A-Za-z])([0-9])/g, "$1-$2").toLowerCase();
const pascal = (name) => name.split("-").map((part) => part[0].toUpperCase() + part.slice(1)).join("");

function attribute(key, value, stroke) {
  const name = key.replace(/[A-Z]/g, (letter) => `-${letter.toLowerCase()}`);
  const text = name === "stroke-width" ? stroke : String(value).replace(/currentColor/g, "black");
  return `${name}="${text}"`;
}

export function svg(nodes, stroke, defaults = {}, overrides = {}) {
  const body = nodes
    .map(([tag, attrs]) => {
      const merged = { ...defaults, ...attrs, ...overrides };
      const fields = Object.entries(merged).filter(([key]) => key !== "key").map(([key, value]) => attribute(key, value, stroke));
      return `<${tag} ${fields.join(" ")}/>`;
    })
    .join("");
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none">${body}</svg>\n`;
}

function hugeiconNodes(require, glyph) {
  const file = require.resolve(`@hugeicons/core-free-icons/${glyph}`);
  const text = readFileSync(file, "utf8");
  const body = text.replace(/^export default .*$/m, "").replace(/^const (\w+) =/m, "return");
  return new Function(body)();
}

async function lucideNodes(require, component) {
  const root = dirname(require.resolve("lucide-react/package.json"));
  let file = join(root, "dist/esm/icons", `${kebab(component)}.mjs`);
  let text = readFileSync(file, "utf8");
  for (let alias = /export \{ default \} from '\.\/([a-z0-9-]+\.mjs)';/.exec(text); alias; alias = /export \{ default \} from '\.\/([a-z0-9-]+\.mjs)';/.exec(text)) {
    file = join(root, "dist/esm/icons", alias[1]);
    text = readFileSync(file, "utf8");
  }
  const data = /const __iconData = (\{[\s\S]*?\n\});/.exec(text);
  if (!data) throw new Error(`${file} has no __iconData`);
  return new Function(`return ${data[1]}`)().node;
}

export function rustEnum(name, entries, assets = "../../assets/") {
  const table = name.replace(/([a-z])([A-Z])/g, "$1_$2").toUpperCase();
  const count = entries.length;
  const variants = entries.map(({ variant }) => `    ${variant},`).join("\n");
  const all = entries.map(({ variant }) => `        ${name}::${variant},`).join("\n");
  const paths = entries.map(({ path }) => `    "${path}",`).join("\n");
  const bytes = entries.map(({ path }) => `    include_bytes!("${assets}${path}"),`).join("\n");
  return `#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ${name} {
${variants}
}

const ${table}_PATHS: [&str; ${count}] = [
${paths}
];

const ${table}_SVGS: [&[u8]; ${count}] = [
${bytes}
];

impl ${name} {
    pub const ALL: [${name}; ${count}] = [
${all}
    ];

    pub const fn path(self) -> &'static str {
        ${table}_PATHS[self as usize]
    }

    pub const fn svg(self) -> &'static [u8] {
        ${table}_SVGS[self as usize]
    }
}
`;
}

export function materialIconTable(pack) {
  const usable = (icon) => !icon.disabled && !icon.enabledFor;
  const files = {};
  const exts = {};
  for (const icon of pack.fileIcons.icons) {
    if (!usable(icon)) continue;
    for (const name of icon.fileNames ?? []) files[name] ??= icon.name;
    for (const ext of icon.fileExtensions ?? []) exts[ext] ??= icon.name;
  }
  const folders = {};
  const specific = pack.folderIcons.find((theme) => theme.name === "specific");
  for (const icon of specific.icons) {
    if (icon.disabled) continue;
    for (const name of icon.folderNames ?? []) {
      for (const query of folderQueries(name)) {
        const found = pack.getFolderIcon({ folderName: query });
        if (found !== "folder") folders[query] ??= found;
      }
    }
  }
  const closed = ["folder", ...Object.values(folders)];
  const named = ["file", ...closed, ...closed.map((name) => `${name}-open`), ...Object.values(files), ...Object.values(exts)];
  const svgs = {};
  for (const name of [...new Set(named)].sort()) {
    const markup = pack.getIconSvg(name);
    if (markup) svgs[name] = markup;
  }
  return { files, exts, folders, svgs };
}

export function folderQueries(name) {
  const queries = [name, `.${name}`, `_${name}`, `-${name}`, `__${name}__`];
  if (/^[._-]/.test(name)) queries.push(name.slice(1));
  if (name.length > 4 && name.startsWith("__") && name.endsWith("__")) queries.push(name.slice(2, -2));
  return queries;
}

export async function exportIcons(root = repository, out = ui) {
  const minicode = createRequire(join(root, "package.json"));
  const minibot = minicode;
  const registry = JSON.parse(readFileSync(join(root, "desktop/scripts/icons.json"), "utf8"));
  const filledHugeicons = new Set(registry.filledHugeicons);
  const markHugeicons = new Set(registry.markHugeicons);
  const assets = join(out, "assets/icons");
  mkdirSync(join(assets, "hugeicons"), { recursive: true });
  mkdirSync(join(assets, "lucide"), { recursive: true });

  const huge = registry.hugeicons;
  const hugeEntries = [];
  const written = new Set();
  for (const { name, glyph, local } of huge) {
    const file = kebab(glyph.replace(/Icon$/, ""));
    if (!written.has(file)) {
      const nodes = local ? registry.localHugeicons[glyph] : hugeiconNodes(minicode, glyph);
      const defaults = local ? { strokeLinecap: "round", strokeLinejoin: "round" } : {};
      const drawn = markHugeicons.has(name) ? markHugeicon(nodes) : svg(nodes, HUGEICONS_STROKE, defaults, HUGEICONS_PROPS);
      writeFileSync(join(assets, "hugeicons", `${file}.svg`), drawn);
      written.add(file);
    }
    hugeEntries.push({ variant: name, path: `icons/hugeicons/${file}.svg` });
    if (filledHugeicons.has(name)) {
      const nodes = local ? registry.localHugeicons[glyph] : hugeiconNodes(minicode, glyph);
      const defaults = local ? { strokeLinecap: "round", strokeLinejoin: "round" } : {};
      writeFileSync(join(assets, "hugeicons", `${file}-filled.svg`), filledHugeicon(nodes, defaults));
      hugeEntries.push({ variant: `${name}Filled`, path: `icons/hugeicons/${file}-filled.svg` });
    }
  }

  writeFileSync(join(out, "assets/hugeicons.LICENSE"), readFileSync(join(dirname(minicode.resolve("@hugeicons/core-free-icons/package.json")), "LICENSE.md")));

  const lucide = registry.lucide;
  const lucideEntries = [];
  const lucideDefaults = { stroke: "currentColor", strokeWidth: LUCIDE_STROKE, strokeLinecap: "round", strokeLinejoin: "round" };
  for (const { name, component } of lucide) {
    const nodes = registry.localLucide[name] ?? (await lucideNodes(minibot, component));
    writeFileSync(join(assets, "lucide", `${name}.svg`), svg(nodes, LUCIDE_STROKE, lucideDefaults));
    lucideEntries.push({ variant: pascal(name), path: `icons/lucide/${name}.svg` });
  }
  writeFileSync(join(out, "assets/lucide.LICENSE"), readFileSync(join(dirname(minibot.resolve("lucide-react/package.json")), "LICENSE")));

  const materialEntry = minicode.resolve("react-material-icon-theme");
  const materialPackage = resolve(dirname(materialEntry), "..");
  const material = await import(pathToFileURL(join(materialPackage, "dist/index.esm.js")).href);
  writeFileSync(join(out, "assets/material-icons.json"), `${JSON.stringify(materialIconTable(material))}\n`);
  writeFileSync(join(out, "assets/material-icons.LICENSE"), readFileSync(join(materialPackage, "LICENSE")));

  mkdirSync(join(out, "src/icon"), { recursive: true });
  mkdirSync(join(out, "src/icon/names"), { recursive: true });
  writeFileSync(join(out, "src/icon/names.rs"), `mod lucide;\npub use self::lucide::LucideIcon;\n\n${rustEnum("HugeIcon", hugeEntries)}`);
  writeFileSync(join(out, "src/icon/names/lucide.rs"), rustEnum("LucideIcon", lucideEntries, "../../../assets/"));
  return { hugeicons: hugeEntries.length, hugeiconFiles: written.size, lucide: lucideEntries.length };
}

export async function publishIcons(root = repository, target = ui, generate = exportIcons) {
  const staging = mkdtempSync(join(target, ".export-icons-"));
  try {
    const counts = await generate(root, staging);
    const missing = OUTPUTS.filter((path) => !existsSync(join(staging, path)));
    if (missing.length > 0) throw new Error(`icons: the export produced no ${missing.join(", ")}, so ${relative(repository, target) || target} keeps its previous icons`);
    for (const path of OUTPUTS) {
      rmSync(join(target, path), { recursive: true, force: true });
      mkdirSync(dirname(join(target, path)), { recursive: true });
      renameSync(join(staging, path), join(target, path));
    }
    return counts;
  } finally {
    rmSync(staging, { recursive: true, force: true });
  }
}

function files(dir) {
  const found = [];
  const walk = (at) => {
    for (const entry of readdirSync(at, { withFileTypes: true })) {
      const path = join(at, entry.name);
      if (entry.isDirectory()) walk(path);
      else found.push(relative(dir, path));
    }
  };
  walk(dir);
  return found.sort();
}

export function treeDifference(expected, actual, paths = OUTPUTS) {
  const list = (dir) =>
    paths.flatMap((path) => {
      const at = join(dir, path);
      if (!existsSync(at)) return [];
      return statSync(at).isDirectory() ? files(at).map((file) => join(path, file)) : [path];
    });
  const want = list(expected);
  const have = new Set(list(actual));
  for (const file of want) {
    if (!have.has(file)) return `missing ${file}`;
    if (!readFileSync(join(expected, file)).equals(readFileSync(join(actual, file)))) return `stale ${file}`;
    have.delete(file);
  }
  const extra = [...have][0];
  return extra ? `unexpected ${extra}` : null;
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  if (process.argv.includes("--check")) {
    const scratch = mkdtempSync(join(tmpdir(), "export-icons-"));
    try {
      await exportIcons(repository, scratch);
      const difference = treeDifference(scratch, ui);
      if (difference) {
        console.error(`icons: desktop/crates/ui is out of date with desktop/scripts/icons.json (${difference}); run node desktop/scripts/export-icons.mjs`);
        process.exitCode = 1;
      } else {
        console.log("icons: ok");
      }
    } finally {
      rmSync(scratch, { recursive: true, force: true });
    }
  } else {
    const counts = await publishIcons();
    console.log(`icons: ${counts.hugeicons} Hugeicons names over ${counts.hugeiconFiles} glyphs, ${counts.lucide} Lucide`);
  }
}
