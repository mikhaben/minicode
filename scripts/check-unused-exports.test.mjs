import assert from 'node:assert/strict';
import test from 'node:test';
import { UNUSED_EXPORT_MESSAGE, unusedExportFindings, unusedExports } from './check-unused-exports.mjs';

test('a new unused export fails and a frozen one passes', () => {
  const found = unusedExports({ issues: [{ file: 'packages/core/src/accounts.ts', exports: [{ name: 'refreshUsage' }, { name: 'cliLoginView' }] }, { file: 'packages/core/src/time.ts', exports: [] }] });
  assert.deepEqual(found, { 'packages/core/src/accounts.ts': ['cliLoginView', 'refreshUsage'] });
  assert.deepEqual(unusedExportFindings(found, { 'packages/core/src/accounts.ts': ['cliLoginView'] }), [`packages/core/src/accounts.ts: refreshUsage ${UNUSED_EXPORT_MESSAGE}`]);
  assert.deepEqual(unusedExportFindings(found, { 'packages/core/src/accounts.ts': ['cliLoginView', 'refreshUsage'] }), []);
});

test('a frozen export that is used again or deleted must leave the baseline', () => {
  assert.deepEqual(unusedExportFindings({}, { 'packages/core/src/accounts.ts': ['refreshUsage'] }), ['scripts/unused-exports-baseline.json: packages/core/src/accounts.ts refreshUsage is used or gone now; remove the entry']);
});
