import { existsSync, readFileSync, readdirSync, statSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const repository = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const normalize = path => path.replaceAll("\\", "/");

export const DEFAULT_ROOTS = ["mobile/minicode-mobile/src", "packages/ui-native/src"];

export const ALLOWLIST = [
  { path: "mobile/minicode-mobile/src/chat/fileIcons.ts", reason: "file-type icon art (react-material-icon-theme SVGs)" },
];

const PALETTE = "slate|gray|zinc|neutral|stone|red|orange|amber|yellow|lime|green|emerald|teal|cyan|sky|blue|indigo|violet|purple|fuchsia|pink|rose";
const PREFIX = "text|bg|border(?:-[trblxyse])?|ring|outline|divide|fill|stroke|from|to|via|decoration|placeholder|caret";

export const RULES = [
  { rule: "color class", pattern: new RegExp(`(?<![\\w-])(?:${PREFIX})-(?:content/|black\\b|white\\b|(?:${PALETTE})-[0-9])[\\w/.\\[\\]-]*`, "g") },
  { rule: "radius class", pattern: /(?<![\w-])rounded-(?:none\b|\[)[^\s"'`]*/g },
  { rule: "radius class", pattern: /(?<![\w-])rounded(?![\w-])/g },
  { rule: "radius class", pattern: /(?<![\w-])rounded-(?:[trblse]{1,2}-)?[234]xl\b/g },
  { rule: "shadow class", pattern: /(?<![\w-])shadow-(?:sm|md|lg|xl|2xl)\b/g },
  { rule: "shadow class", classes: true, pattern: /(?<![\w.-])shadow(?![\w-])/g },
  { rule: "hex color", pattern: /#[0-9a-fA-F]{3,8}\b/g },
  { rule: "color function", pattern: /\b(?:rgba?|hsl)\(/g },
  { rule: "numeric borderRadius", pattern: /\bborderRadius:\s*-?[0-9.]+/g },
  { rule: "shadow literal", pattern: /\bshadow(?:Color|Opacity):\s*(?:["'`]|-?[0-9.])/g },
];

const SCANNED = /\.(?:ts|tsx|css)$/;
const COMMENT_LINE = /^\s*(?:\/\/|\/\*|\*)/;

export function skipped(path) {
  const file = normalize(path);
  return /\.test\./.test(file) || file.includes("/testing/") || file.startsWith("testing/") || file.startsWith("packages/theme/")
    || ALLOWLIST.some(entry => entry.path === file);
}

export function scanText(path, text) {
  const file = normalize(path);
  if (skipped(file) || !SCANNED.test(file)) return [];
  const css = file.endsWith(".css");
  const rules = RULES.filter(({ classes }) => !(classes && css));
  const findings = [];
  text.split("\n").forEach((line, index) => {
    const reported = new Set();
    const comment = COMMENT_LINE.test(line);
    for (const { rule, classes, pattern } of rules) {
      if (classes && comment) continue;
      for (const match of line.matchAll(pattern)) {
        if (reported.has(match.index)) continue;
        reported.add(match.index);
        findings.push(`${file}:${index + 1}: ${match[0]} — ${rule}`);
      }
    }
  });
  return findings;
}

function files(path) {
  if (!existsSync(path)) return [];
  if (!statSync(path).isDirectory()) return [path];
  return readdirSync(path).flatMap(name => name === "node_modules" ? [] : files(join(path, name)));
}

export function checkThemeLiterals(paths = DEFAULT_ROOTS, root = repository) {
  const findings = paths.length ? [] : ["theme literals: no roots requested"];
  for (const path of paths) {
    const eligible = files(resolve(root, path)).filter(file => SCANNED.test(file) && !skipped(normalize(relative(root, file))));
    if (!existsSync(resolve(root, path))) findings.push(`theme literals: missing root ${path}`);
    else if (!eligible.length) findings.push(`theme literals: no eligible source in ${path}`);
  }
  const scanned = paths.flatMap(path => files(resolve(root, path)))
    .map(file => normalize(relative(root, file)))
    .filter(file => SCANNED.test(file) && !skipped(file));
  findings.push(...scanned.flatMap(file => scanText(file, readFileSync(join(root, file), "utf8"))));
  return { files: scanned.length, findings };
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const args = process.argv.slice(2);
  const missing = args.filter(path => !existsSync(resolve(process.cwd(), path)));
  if (missing.length) {
    console.error(`theme literals: no such path: ${missing.join(", ")}`);
    process.exit(2);
  }
  const { files: count, findings } = checkThemeLiterals(args.length ? args.map(path => relative(repository, resolve(process.cwd(), path))) : DEFAULT_ROOTS);
  if (findings.length) {
    console.error(findings.join("\n"));
    console.error(`theme literals: ${findings.length} hand-typed theme values; use a role from @minicode/theme or add an allowlist entry with its reason`);
    process.exit(1);
  }
  console.log(`theme literals: ok (${count} files)`);
}
