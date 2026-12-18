import { createHash } from "node:crypto";
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join, relative, resolve, sep } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const vendor = resolve(dirname(fileURLToPath(import.meta.url)), "../vendor");

const COPIES = [
  { dir: "syntaxmate", header: /^syntaxmate \S+ crate-sha256 [0-9a-f]{64}$/, expected: "syntaxmate <version> crate-sha256 <digest>", fix: "record the change as a syntaxmate row in PATCHES.md, or run vendor-syntaxmate.sh" },
];
const SOURCE_LINE = /^sha256 ([0-9a-f]{64}) (\S+)$/;

function files(path) {
  return readdirSync(path, { withFileTypes: true }).flatMap((entry) => {
    const child = join(path, entry.name);
    return entry.isDirectory() ? files(child) : [child];
  });
}

function sha256(path) {
  return createHash("sha256").update(readFileSync(path)).digest("hex");
}

export function checkSourcedCopy(root, { dir, header, expected, fix }, patched = new Set()) {
  const base = join(root, dir);
  const sourcePath = join(base, "SOURCE");
  if (!existsSync(sourcePath)) return [`${dir}/SOURCE is missing; ${fix}`];
  const [first, ...lines] = readFileSync(sourcePath, "utf8").trimEnd().split("\n");
  const findings = [];
  if (!header.test(first)) findings.push(`${dir}/SOURCE: first line is not ${expected}: ${first}`);
  const listed = new Set();
  for (const line of lines) {
    const match = SOURCE_LINE.exec(line);
    if (!match) {
      findings.push(`${dir}/SOURCE: unreadable line: ${line}`);
      continue;
    }
    const [, digest, path] = match;
    listed.add(path);
    const file = join(base, path);
    if (!existsSync(file)) findings.push(`${dir}/${path}: listed in SOURCE but missing`);
    else if (sha256(file) !== digest && !patched.has(`${dir}/${path}`)) findings.push(`${dir}/${path}: digest differs from SOURCE; the copy was edited, ${fix}`);
  }
  for (const file of files(base)) {
    const path = relative(base, file).split(sep).join("/");
    if (path !== "SOURCE" && !listed.has(path)) findings.push(`${dir}/${path}: not listed in SOURCE`);
  }
  return findings;
}

export function patchRows(text) {
  return text.split("\n").flatMap((line) => {
    const cells = line.split("|").slice(1, -1).map((cell) => cell.trim());
    if (cells.length !== 3 || cells[0] === "Patch" || /^-+$/.test(cells[0])) return [];
    const markers = [...cells[2].matchAll(/`([^`]+)`/g)].map((match) => match[1]);
    return markers.length ? [{ patch: cells[0], path: markers[0], text: markers[1] }] : [];
  });
}

export function checkPatches(root) {
  const patches = join(root, "PATCHES.md");
  if (!existsSync(patches)) return ["PATCHES.md is missing"];
  const rows = patchRows(readFileSync(patches, "utf8"));
  if (!rows.length) return ["PATCHES.md lists no patch markers"];
  return rows.flatMap(({ patch, path, text }) => {
    const file = join(root, path);
    if (!existsSync(file) || !statSync(file).isFile()) return [`patch "${patch}": marker file ${path} is missing`];
    if (text && !readFileSync(file, "utf8").includes(text)) return [`patch "${patch}": ${path} no longer contains ${text}`];
    return [];
  });
}

export function checkVendor(root = vendor) {
  const patches = join(root, "PATCHES.md");
  const patched = new Set(existsSync(patches) ? patchRows(readFileSync(patches, "utf8")).map((row) => row.path) : []);
  return [...COPIES.flatMap((copy) => checkSourcedCopy(root, copy, patched)), ...checkPatches(root)];
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const findings = checkVendor();
  if (findings.length) {
    console.error(findings.join("\n"));
    console.error(`vendor: ${findings.length} findings`);
    process.exit(1);
  }
  console.log("vendor: ok");
}
