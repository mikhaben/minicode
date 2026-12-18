import { createRequire } from 'node:module';
import { readFileSync, readdirSync } from 'node:fs';
import { dirname, join, posix, relative, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { closing, COMMENT_MESSAGE, commentEnd, commentSignature, lexRust, TEST_MODULE, TEST_SOURCE } from './check-native-source.mjs';

const repository = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const baseline = JSON.parse(readFileSync(join(repository, 'scripts/code-standards-baseline.json'), 'utf8'));
const backendTestSleeps = JSON.parse(readFileSync(join(repository, 'scripts/backend-test-sleeps.json'), 'utf8'));
const ignored = new Set(['node_modules', 'target', 'vendor']);
const RUST_ROOTS = ['backend', 'desktop', '.agents'];
const TEST_SUPPORT = 'backend/crates/core/testkit/';
const SLEEP_CALL = /(?<![\w.:])(?:(?:std\s*::\s*)?thread\s*::\s*sleep|(?:tokio\s*::\s*)?time\s*::\s*sleep(?:_until)?|sleep(?:_until)?)\s*\(/g;
const PAUSED_TEST = /#\[tokio\s*::\s*test\s*\([^\]]*start_paused\s*=\s*true[^\]]*\)\]\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?async\s+$/;
export const TEST_SLEEP_MESSAGE = 'test waits on wall time; wait for a positive completion signal or a pause point, or sleep under paused Tokio time (#[tokio::test(start_paused = true)] or tokio::time::pause() earlier in the same function); a real-I/O wait needs a counted, reasoned entry in scripts/backend-test-sleeps.json';

export function rustComments(text) {
  return lexRust(text).comments.map(index => {
    const body = text.slice(index, commentEnd(text, index));
    return {
      line: text.slice(0, index).split('\n').length,
      signature: commentSignature(text, index),
      protocolDoc: body.startsWith('#') || (body.startsWith('///') && !body.startsWith('////')) || body.startsWith('//!') || (body.startsWith('/**') && !body.startsWith('/***')) || body.startsWith('/*!'),
    };
  });
}

export function rustFindings(file, text, frozen = {}) {
  const comments = rustComments(text).filter(comment => !(file.startsWith('backend/crates/core/protocol/src/') && comment.protocolDoc));
  const used = new Map();
  const findings = [];
  for (const comment of comments) {
    const count = (used.get(comment.signature) ?? 0) + 1;
    used.set(comment.signature, count);
    if (count > (frozen.comments?.filter(entry => entry.signature === comment.signature).length ?? 0)) findings.push(`${file}:${comment.line}: ${COMMENT_MESSAGE}`);
  }
  const lines = text.length ? text.split('\n').length - Number(text.endsWith('\n')) : 0;
  const limit = Math.max(1000, frozen.lines ?? 0);
  if (lines > limit) findings.push(`${file}: ${lines} lines exceeds ${limit}; split by responsibility`);
  return findings;
}

const OUT_OF_LINE_MODULE = /((?:#\[[^\]]*\]\s*)+)(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*;/g;

export function testModuleFiles(file, text) {
  const { code } = lexRust(text);
  const dir = posix.dirname(file);
  const children = /(?:^|\/)(?:lib|main|mod)\.rs$/.test(file) ? dir : file.slice(0, -'.rs'.length);
  return [...code.matchAll(OUT_OF_LINE_MODULE)].flatMap(match => {
    if (!/#\[cfg\(test\)\]/.test(match[1])) return [];
    const path = text.slice(match.index, match.index + match[1].length).match(/#\[path\s*=\s*"([^"]+)"\]/)?.[1];
    return path ? [posix.join(dir, path)] : [posix.join(children, `${match[2]}.rs`), posix.join(children, match[2], 'mod.rs')];
  });
}

export function insideTestModules(testFiles) {
  const folders = [...testFiles].map(file => (file.endsWith('/mod.rs') ? posix.dirname(file) : file.slice(0, -'.rs'.length)) + '/');
  return file => testFiles.has(file) || folders.some(folder => file.startsWith(folder));
}

function testRegions(file, code, testModule) {
  if (testModule || TEST_SOURCE.test(file) || file.startsWith(TEST_SUPPORT)) return [[0, code.length]];
  return [...code.matchAll(TEST_MODULE)].map(match => {
    const open = match.index + match[0].length - 1;
    return [open, closing(code, open)];
  });
}

function underPausedTime(code, index) {
  for (const match of code.matchAll(/\bfn\s+\w+[^{;]*\{/g)) {
    if (match.index > index) break;
    const open = match.index + match[0].length - 1;
    if (closing(code, open) < index) continue;
    if (PAUSED_TEST.test(code.slice(Math.max(0, match.index - 400), match.index))) return true;
    if (/\btime\s*::\s*pause\s*\(\s*\)/.test(code.slice(open, index))) return true;
  }
  return false;
}

export function testSleeps(file, text, testModule = false) {
  if (!file.startsWith('backend/')) return [];
  const { code } = lexRust(text);
  const regions = testRegions(file, code, testModule);
  const occurrences = new Map();
  const sites = [];
  for (const match of code.matchAll(SLEEP_CALL)) {
    if (/\bfn\s+$/.test(code.slice(Math.max(0, match.index - 8), match.index))) continue;
    if (!regions.some(([start, end]) => match.index >= start && match.index <= end)) continue;
    if (!match[0].includes('thread') && underPausedTime(code, match.index)) continue;
    const literal = text.slice(match.index, closing(code, match.index + match[0].length - 1) + 1);
    const occurrence = (occurrences.get(literal) ?? 0) + 1;
    occurrences.set(literal, occurrence);
    sites.push({ file, line: text.slice(0, match.index).split('\n').length, literal, occurrence });
  }
  return sites;
}

export function sleepFindings(sites, allowlist = backendTestSleeps) {
  const unused = new Set(allowlist);
  const findings = [];
  for (const site of sites) {
    const entry = allowlist.find(candidate => candidate.file === site.file && candidate.literal === site.literal && candidate.occurrence === site.occurrence);
    if (entry) unused.delete(entry);
    else findings.push(`${site.file}:${site.line}: ${TEST_SLEEP_MESSAGE}`);
  }
  for (const entry of unused) findings.push(`scripts/backend-test-sleeps.json: ${entry.file} no longer has occurrence ${entry.occurrence} of ${entry.literal}; remove the entry`);
  return findings;
}

function sources(root) {
  return readdirSync(root, { withFileTypes: true }).flatMap(entry => {
    if (ignored.has(entry.name) || entry.name.startsWith('.')) return [];
    const path = join(root, entry.name);
    if (path === join(repository, 'desktop/parity/corpus')) return [];
    return entry.isDirectory() ? sources(path) : path.endsWith('.rs') ? [path] : [];
  });
}

export function checkRust(roots = RUST_ROOTS) {
  const files = roots.flatMap(root => sources(join(repository, root))).map(path => {
    const file = relative(repository, path).replaceAll('\\', '/');
    return { file, text: readFileSync(path, 'utf8') };
  });
  const inTestModule = insideTestModules(new Set(files.flatMap(({ file, text }) => testModuleFiles(file, text))));
  const findings = files.flatMap(({ file, text }) => rustFindings(file, text, baseline.files[file]));
  if (!roots.includes('backend')) return findings;
  return [...findings, ...sleepFindings(files.flatMap(({ file, text }) => testSleeps(file, text, inTestModule(file))))];
}

export async function checkTypeScript() {
  const require = createRequire(join(repository, 'mobile/minicode-mobile/package.json'));
  const { ESLint } = require('eslint');
  const eslint = new ESLint({ cwd: repository, allowInlineConfig: false, overrideConfigFile: join(repository, 'eslint.config.cjs') });
  const results = await eslint.lintFiles(['**/*.{ts,tsx,mts,cts,js,mjs,cjs}']);
  const formatter = await eslint.loadFormatter('stylish');
  const output = formatter.format(results);
  if (output) console.error(output);
  return results.reduce((count, result) => count + result.errorCount + result.warningCount, 0);
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const rustOnly = process.argv.includes('--rust');
  const findings = checkRust(process.argv.includes('--backend') ? ['backend'] : RUST_ROOTS);
  if (findings.length) console.error(findings.join('\n'));
  const errors = findings.length + (rustOnly ? 0 : await checkTypeScript());
  if (errors) process.exitCode = 1;
  else console.log('code-standards: ok');
}
