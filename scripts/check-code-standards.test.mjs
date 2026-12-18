import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import { resolve } from 'node:path';
import test from 'node:test';
import { readFileSync } from 'node:fs';
import { insideTestModules, rustComments, rustFindings, sleepFindings, testModuleFiles, testSleeps } from './check-code-standards.mjs';

const require = createRequire(resolve('mobile/minicode-mobile/package.json'));
const { Linter } = require('eslint');
const standards = createRequire(import.meta.url)('./eslint-standards.cjs');
const lint = source => new Linter().verify(source, [
  { linterOptions: { noInlineConfig: true } },
  { plugins: { standards: { rules: { 'no-comments': standards.noComments } } }, rules: { 'standards/no-comments': 'error', 'max-lines': ['error', { max: 1000 }] } },
], { filename: 'fixture.js', allowInlineConfig: false });

test('TypeScript policy rejects prose and attempts to disable itself, but permits tool directives and string markers', () => {
  for (const source of ['// planted\nconst x = 1;', '/* eslint-disable */\n// planted', '/* planted */', '/** docs */']) {
    assert.ok(lint(source).some(message => message.ruleId === 'standards/no-comments'), source);
  }
  for (const source of ['const url = "https://example.test";', '// @ts-expect-error intentional bad fixture\nconst x = 1;', '/* @license MIT */\nconst x = 1;', '// prettier-ignore\nconst x = 1;']) {
    assert.deepEqual(lint(source), [], source);
  }
  assert.ok(lint('// prettier-ignore prose\nconst x = 1;').length);
  assert.ok(lint('const x = 1;\n/* @license prose */').length);
});

test('phone code gets provider data through the machine, including interpolated paths', () => {
  const check = (source, filename = 'mobile/minicode-mobile/src/data/accounts.js') => new Linter().verify(source, standards(), { filename });
  for (const source of ['read("~/.codex/auth.json")', 'read(`${home}/.pi/agent/auth.json`)', 'join(home, ".gemini", "antigravity-cli")']) {
    assert.ok(check(source).some(issue => issue.ruleId === 'standards/provider-folder'), source);
    assert.deepEqual(check(source, 'mobile/minibot-mobile/src/live/Accounts.test.js'), []);
  }
  assert.deepEqual(check('host.call("accounts.list", {provider: "codex"})'), []);
});

test('the line limit accepts 1000 and rejects 1001 lines, including empty lines', () => {
  assert.deepEqual(lint('\n'.repeat(1000)), []);
  assert.ok(lint('\n'.repeat(1001)).some(message => message.ruleId === 'max-lines'));
  assert.deepEqual(rustFindings('backend/src/x.rs', '\n'.repeat(1000)), []);
  assert.ok(rustFindings('backend/src/x.rs', '\n'.repeat(1001)).some(message => message.includes('1001 lines exceeds 1000')));
  assert.deepEqual(rustFindings('backend/src/x.rs', '\n'.repeat(1200), { lines: 1200 }), []);
  assert.ok(rustFindings('backend/src/x.rs', '\n'.repeat(1201), { lines: 1200 }).length);
});

test('Rust comment freezes are counted by exact text in one file and do not mistake literals or nested comments for code', () => {
  const file = 'backend/src/x.rs';
  const source = '/* outer /* inner */ tail */\nconst URL: &str = r###"// text /* text */"###;';
  const comments = rustComments(source);
  assert.equal(comments.length, 1);
  assert.equal(rustFindings(file, source).length, 1);
  assert.deepEqual(rustFindings(file, source, { comments }), []);
  assert.ok(rustFindings(file, `${source}\n/* outer /* inner */ tail */`, { comments }).length);
  assert.ok(rustFindings(file, source.replace('tail', 'changed'), { comments }).length);
  assert.deepEqual(rustFindings(file, `const S: &str = "// string"; let c = '/';`), []);
  assert.deepEqual(rustFindings(file, 'let c = cr#"embedded " // not a comment"#;'), []);
});

test('schema documentation remains allowed only in the protocol source, ordinary comments do not', () => {
  const protocol = 'backend/crates/core/protocol/src/types.rs';
  assert.deepEqual(rustFindings(protocol, '/// Schema description\nstruct S;'), []);
  assert.deepEqual(rustFindings(protocol, '/** Schema description */\nstruct S;'), []);
  assert.deepEqual(rustFindings(protocol, '///'), []);
  assert.ok(rustFindings(protocol, '// planted\nstruct S;').length);
  assert.ok(rustFindings('backend/src/x.rs', '/// planted\nstruct S;').length);
});

test('a doc attribute is a comment outside the protocol schema, and strings that hold one are not', () => {
  const protocol = 'backend/crates/core/protocol/src/settings.rs';
  assert.deepEqual(rustFindings(protocol, '#[doc = "Schema description"]\nstruct S;'), []);
  assert.deepEqual(rustFindings('desktop/crates/ui/src/x.rs', '#[doc = "planted"]\nstruct S;'), ['desktop/crates/ui/src/x.rs:1: comment or doc attribute; say it with a name, a type, an assertion or a test']);
  assert.ok(rustFindings('backend/src/x.rs', 'mod m {\n    #![doc = concat!("a", "b")]\n}').some(finding => finding.startsWith('backend/src/x.rs:2:')));
  assert.deepEqual(rustFindings('backend/src/x.rs', 'const S: &str = "#[doc = \\"x\\"]";\nconst R: &str = r#"#[doc = "x"]"#;\n#[doc(hidden)]\nstruct S;'), []);
});

test('the installed TypeScript parser rejects JSX comments and preserves a counted legacy baseline', async () => {
  const { ESLint } = require('eslint');
  const eslint = new ESLint({ cwd: resolve('.'), allowInlineConfig: false, overrideConfigFile: resolve('eslint.config.cjs') });
  const [jsx] = await eslint.lintText('const view = <div>{/* planted */}</div>;', { filePath: 'packages/core/src/policy-fixture.tsx' });
  assert.ok(jsx.messages.some(message => message.ruleId === 'standards/no-comments'));
  const baseline = JSON.parse(readFileSync(resolve('scripts/code-standards-baseline.json'), 'utf8'));
  const file = Object.keys(baseline.files).find(file => file.endsWith('.ts') && baseline.files[file].comments?.length);
  assert.ok(file);
  const source = readFileSync(resolve(file), 'utf8');
  const [legacy] = await eslint.lintText(source, { filePath: file });
  assert.equal(legacy.errorCount, 0);
  const [planted] = await eslint.lintText(`${source}\n// planted new violation\n`, { filePath: file });
  assert.ok(planted.messages.some(message => message.ruleId === 'standards/no-comments'));
});

test('the installed config holds JavaScript to the comment and line policy, keeps its frozen comments and skips plan references', async () => {
  const { ESLint } = require('eslint');
  const eslint = new ESLint({ cwd: resolve('.'), allowInlineConfig: false, overrideConfigFile: resolve('eslint.config.cjs') });
  const rules = async (source, filePath) => (await eslint.lintText(source, { filePath }))[0].messages.map(message => message.ruleId);
  for (const filePath of ['scripts/policy-fixture.mjs', 'desktop/scripts/policy-fixture.cjs', 'mobile/minicode-mobile/policy-fixture.js']) {
    assert.ok((await rules('// planted\nconst x = 1;\n', filePath)).includes('standards/no-comments'), filePath);
  }
  assert.ok((await rules('\n'.repeat(1001), 'scripts/policy-fixture.mjs')).includes('max-lines'));
  assert.ok(!(await rules('// planted\nconst x = 1;\n', 'docs/plans/refs/2026-01-01-fixture/a.js')).includes('standards/no-comments'));
  const frozen = readFileSync(resolve('scripts/app-release.cjs'), 'utf8');
  assert.deepEqual(await rules(frozen, 'scripts/app-release.cjs'), []);
  assert.ok((await rules(`${frozen}\n// planted new violation\n`, 'scripts/app-release.cjs')).includes('standards/no-comments'));
});

test('a TypeScript screen that words a time or calls a locale date formatter fails outside the shared time module', async () => {
  const { ESLint } = require('eslint');
  const eslint = new ESLint({ cwd: resolve('.'), allowInlineConfig: false, overrideConfigFile: resolve('eslint.config.cjs') });
  const timeErrors = async (source, filePath) => (await eslint.lintText(source, { filePath }))[0].messages.filter(message => message.ruleId === 'standards/time-wording');
  const screen = 'packages/minibot/src/time-fixture.ts';
  for (const source of [
    'export const a = (m: number) => `${m} min ago`;',
    'export const b = "Just now";',
    'export const c = (t: number) => new Date(t).toLocaleDateString(undefined, { month: "short" });',
    'export const d = (t: number) => new Date(t).toLocaleTimeString();',
    'export const e = new Intl.DateTimeFormat("en", { weekday: "long" });',
  ]) {
    assert.equal((await timeErrors(source, screen)).length, 1, source);
  }
  assert.equal((await timeErrors('export const f = () => <Text>3 days ago</Text>;', 'mobile/minibot-mobile/src/time-fixture.tsx')).length, 1);
  assert.deepEqual(await timeErrors('export const g = "Agora"; export const h = (n: number) => n.toLocaleString("en-US");', screen), []);
  assert.deepEqual(await timeErrors('export const i = new Intl.DateTimeFormat("en");', 'packages/core/src/time.ts'), []);
  assert.deepEqual(await timeErrors('export const j = "5m ago";', 'packages/core/src/time-fixture.test.ts'), []);
  assert.deepEqual(await timeErrors('export const k = "Archived just now";', 'packages/minibot/src/reducer.ts'), []);
  assert.equal((await timeErrors('export const l = "Updated just now";', 'packages/minibot/src/reducer.ts')).length, 1);
});

test('a backend test that sleeps on wall time is a finding, while paused Tokio time, production code and desktop files are not', () => {
  const test = 'backend/server/tests/it/x.rs';
  const lines = sites => sites.map(site => site.line);
  assert.deepEqual(lines(testSleeps(test, 'fn a() {\n    std::thread::sleep(Duration::from_millis(5));\n}')), [2]);
  assert.deepEqual(lines(testSleeps(test, 'async fn a() {\n    tokio::time::sleep(Duration::from_millis(5)).await;\n}')), [2]);
  assert.deepEqual(lines(testSleeps(test, 'use tokio::time::sleep;\nasync fn a() {\n    sleep(Duration::from_millis(5)).await;\n}')), [3]);
  assert.deepEqual(testSleeps(test, '#[tokio::test(start_paused = true)]\nasync fn a() {\n    tokio::time::sleep(Duration::from_secs(5)).await;\n}'), []);
  assert.deepEqual(testSleeps(test, 'async fn a() {\n    tokio::time::pause();\n    tokio::time::sleep(Duration::from_secs(5)).await;\n}'), []);
  assert.deepEqual(lines(testSleeps(test, '#[tokio::test(start_paused = true)]\nasync fn a() {\n    std::thread::sleep(Duration::from_millis(5));\n}')), [3]);
  assert.deepEqual(testSleeps(test, 'fn sleep(time: Duration) {}\nfn a() { helper.sleep(time); support::sleep(time); }'), []);
  const mixed = 'async fn run() { tokio::time::sleep(BACKOFF).await; }\n#[cfg(test)]\nmod tests {\n    fn a() { std::thread::sleep(WAIT); }\n}';
  assert.deepEqual(lines(testSleeps('backend/crates/x/src/lib.rs', mixed)), [4]);
  assert.deepEqual(lines(testSleeps('backend/crates/core/testkit/src/shell.rs', 'fn a() { std::thread::sleep(WAIT); }')), [1]);
  assert.deepEqual(testSleeps('desktop/crates/x/tests/y.rs', 'fn a() { std::thread::sleep(WAIT); }'), []);
});

test('backend test sleep allowances are counted per file and literal, and a stale allowance is a finding', () => {
  const file = 'backend/server/tests/it/x.rs';
  const sites = testSleeps(file, 'fn a() { std::thread::sleep(WAIT); }\nfn b() { std::thread::sleep(WAIT); }');
  const entry = { file, literal: 'std::thread::sleep(WAIT)', occurrence: 1, reason: 'real socket wait' };
  const findings = sleepFindings(sites, [entry]);
  assert.equal(findings.length, 1);
  assert.match(findings[0], /^backend\/server\/tests\/it\/x\.rs:2: test waits on wall time/);
  assert.deepEqual(sleepFindings([], [entry]), [`scripts/backend-test-sleeps.json: ${file} no longer has occurrence 1 of std::thread::sleep(WAIT); remove the entry`]);
});

test('every backend test sleep allowance carries a reason', () => {
  for (const entry of JSON.parse(readFileSync('scripts/backend-test-sleeps.json', 'utf8'))) assert.ok(entry.reason?.trim(), JSON.stringify(entry));
});

test('out-of-line #[cfg(test)] modules resolve to their files, which count as test code with everything below them', () => {
  assert.deepEqual(testModuleFiles('backend/crates/s/src/core.rs', 'mod handle;\n#[cfg(test)]\npub(crate) mod fixtures;\nmod other;'), ['backend/crates/s/src/core/fixtures.rs', 'backend/crates/s/src/core/fixtures/mod.rs']);
  assert.deepEqual(testModuleFiles('backend/crates/s/src/lib.rs', '#[cfg(test)]\nmod perf;'), ['backend/crates/s/src/perf.rs', 'backend/crates/s/src/perf/mod.rs']);
  assert.deepEqual(testModuleFiles('backend/crates/s/src/a/mod.rs', '#[cfg(test)] mod b;'), ['backend/crates/s/src/a/b.rs', 'backend/crates/s/src/a/b/mod.rs']);
  assert.deepEqual(testModuleFiles('backend/crates/i/src/x/core.rs', '#[path = "core_checks.rs"]\n#[cfg(test)]\nmod checks;'), ['backend/crates/i/src/x/core_checks.rs']);
  assert.deepEqual(testModuleFiles('backend/crates/s/src/lib.rs', '#[cfg(feature = "x")]\nmod gated;\n// #[cfg(test)] mod note;\n#[cfg(test)]\nmod inline {}'), []);
  const inTestModule = insideTestModules(new Set(['backend/crates/s/src/core/fixtures.rs', 'backend/crates/s/src/a/b/mod.rs']));
  assert.equal(inTestModule('backend/crates/s/src/core/fixtures.rs'), true);
  assert.equal(inTestModule('backend/crates/s/src/core/fixtures/helpers.rs'), true);
  assert.equal(inTestModule('backend/crates/s/src/a/b/c.rs'), true);
  assert.equal(inTestModule('backend/crates/s/src/core/handle.rs'), false);
  const sleep = 'fn a() { std::thread::sleep(WAIT); }';
  assert.deepEqual(testSleeps('backend/crates/s/src/core/fixtures.rs', sleep), []);
  assert.equal(testSleeps('backend/crates/s/src/core/fixtures.rs', sleep, true).length, 1);
});
