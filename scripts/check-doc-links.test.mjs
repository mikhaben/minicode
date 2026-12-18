import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';
import { checkDocLinks } from './check-doc-links.mjs';

const script = fileURLToPath(new URL('./check-doc-links.mjs', import.meta.url));
const SOURCE = ['use std::fs;', '', '#[derive(Debug)]', 'pub struct Order {', '    id: u64,', '}', '', 'impl Order {', '    pub fn total(&self) -> u64 {', '        0', '    }', '}', ''].join('\n');

function fixture(t, files) {
  const root = mkdtempSync(join(tmpdir(), 'minicode-doc-links-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  for (const [path, text] of Object.entries({ 'src/orders.rs': SOURCE, ...files })) {
    mkdirSync(join(root, dirname(path)), { recursive: true });
    writeFileSync(join(root, path), text);
  }
  return root;
}

test('a line anchor past the end of its file is reported with the file length', t => {
  const root = fixture(t, { 'docs/features/orders.md': '# Orders\n\n- [Order](../../src/orders.rs#L40): the order.\n' });
  assert.deepEqual(checkDocLinks(root).problems, [
    'docs/features/orders.md:3: [Order](../../src/orders.rs#L40): lines 40-40 are not inside src/orders.rs, which has 12 lines; find the symbol and link its current line',
  ]);
});

test('a symbol that moved more than three lines from its anchor is reported with the lines where it is now', t => {
  const root = fixture(t, { 'AGENTS.md': 'See [total](src/orders.rs#L1).\n' });
  assert.deepEqual(checkDocLinks(root).problems, ['AGENTS.md:1: [total](src/orders.rs#L1): total is not on lines 1-4 of src/orders.rs; it appears at line 9']);
});

test('a symbol within three lines of its anchor passes, so an attribute or doc line above a declaration may be linked', t => {
  const root = fixture(t, { 'AGENTS.md': '[Order](src/orders.rs#L3), [`Order::total`](src/orders.rs#L12) and [Order](src/orders.rs#L2-L4)\n' });
  assert.deepEqual(checkDocLinks(root).problems, []);
});

test('a path segment of a longer name does not count as the symbol', t => {
  const root = fixture(t, { 'AGENTS.md': '[Ord](src/orders.rs#L4)\n' });
  assert.equal(checkDocLinks(root).problems.length, 1);
});

test('a link to a missing file is reported, and a link to an existing file or folder without an anchor passes', t => {
  const root = fixture(t, { 'test/TESTING.md': '[orders](../src/orders.rs), [src](../src/), [gone](../src/gone.rs)\n' });
  assert.deepEqual(checkDocLinks(root).problems, ['test/TESTING.md:1: [gone](../src/gone.rs): src/gone.rs does not exist; point the link at the file that holds it now']);
});

test('link text that names the target file or is prose gets only the range check', t => {
  const root = fixture(t, { 'DEV.md': '[orders.rs](src/orders.rs#L1) and [the impl block](src/orders.rs#L11)\n' });
  assert.deepEqual(checkDocLinks(root).problems, []);
});

test('web links, same-file headings and links inside code are not checked', t => {
  const markdown = ['[site](https://example.com/x#L9) [top](#orders) `[x](gone.rs)`', '```md', '[y](gone.rs)', '```', ''].join('\n');
  const root = fixture(t, { 'AGENTS.md': markdown });
  assert.deepEqual(checkDocLinks(root), { problems: [], checked: 2, docs: 1 });
});

test('dated plans are outside the checked documents', t => {
  const root = fixture(t, { 'docs/plans/2026-01-01-old.md': '[gone](../../src/gone.rs)\n', 'backend/docs/plans/2026-01-01-old.md': '[gone](../../../src/gone.rs)\n', 'docs/features/README.md': '[orders](../../src/orders.rs)\n' });
  assert.deepEqual(checkDocLinks(root), { problems: [], checked: 1, docs: 1 });
});

test('the backend handbooks and the docs the agent instructions link to are checked', t => {
  const root = fixture(t, {
    'backend/DEV.md': '[Order](../src/orders.rs#L99)\n',
    'backend/docs/protocol.md': '[total](../../src/orders.rs#L1)\n',
    'desktop/vendor/PATCHES.md': '[gone](gone.rs)\n',
    'mobile/minibot-mobile/README.md': '[gone](gone.rs)\n',
  });
  assert.deepEqual(checkDocLinks(root).problems.map(problem => problem.split(':')[0]), ['backend/DEV.md', 'desktop/vendor/PATCHES.md', 'mobile/minibot-mobile/README.md', 'backend/docs/protocol.md']);
});

test('the command exits non-zero naming each broken link, and zero once every link resolves', t => {
  const broken = fixture(t, { 'AGENTS.md': '[Order](src/orders.rs#L99)\n' });
  const failed = spawnSync(process.execPath, [script, broken], { encoding: 'utf8', timeout: 30_000 });
  assert.equal(failed.status, 1, failed.stderr);
  assert.match(failed.stderr, /^AGENTS\.md:1: \[Order\]\(src\/orders\.rs#L99\): lines 99-99 are not inside/);
  assert.match(failed.stderr, /doc links: 1 of 1 links in 1 docs do not resolve/);
  const clean = fixture(t, { 'AGENTS.md': '[Order](src/orders.rs#L4)\n' });
  const passed = spawnSync(process.execPath, [script, clean], { encoding: 'utf8', timeout: 30_000 });
  assert.equal(passed.status, 0, passed.stderr);
  assert.equal(passed.stdout.trim(), 'doc links: all 1 links in 1 docs resolve');
});
